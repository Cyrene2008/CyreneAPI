//! 集成测试：本地起真实 axum 服务，上游全部用本地桩 / mock，不访问外网。
//!
//! 覆盖 SPEC 第八节六组：
//! (a) 地名解析（真实 data/places.jsonc + 层级优先 + 上游兜底）
//! (b) 输入归一化（全角 / 前后空格 / 大小写）
//! (c) 认不出 → 404 + error.code == "not_found"
//! (d) 限流连打 per_minute+1 次，最后一次 429（health 不计入）
//! (e) /api/v1/quote 与 /v1/quote 结构一致
//! (f) 天气 mock 上游：字段映射正确、第二次 cached:true

use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

use async_trait::async_trait;
use axum::{http::header, routing::get, Router};
use cyrene_api::{
    app,
    config::Config,
    error::ApiError,
    place::{resolve_local, Level, PlaceEntry, PlaceSearch},
    state::AppState,
};
use serde_json::Value;

const WEATHER_FIXTURE: &str = include_str!("fixtures/xiaomi_weather.json");

// ---------------------------------------------------------------- 辅助

fn base() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn test_config() -> Config {
    let mut config = Config::default();
    // 单测默认关限流，只有限流用例自行打开。
    config.ratelimit.enabled = false;
    // 清掉默认的分模块限额，让 per_minute 当统一兜底；限流用例自己按需插入。
    config.ratelimit.per_module.clear();
    config
}

/// 固定作答的地名搜索桩；同时记录被调用次数，用来证明本地索引优先。
struct MockSearch {
    answer: Mutex<Option<PlaceEntry>>,
    calls: AtomicUsize,
}

impl MockSearch {
    fn new(answer: Option<PlaceEntry>) -> Arc<Self> {
        Arc::new(Self { answer: Mutex::new(answer), calls: AtomicUsize::new(0) })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl PlaceSearch for MockSearch {
    async fn search(&self, _query: &str) -> Result<Option<PlaceEntry>, ApiError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.answer.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }
}

fn state_with(search: Arc<dyn PlaceSearch>, config: Config) -> Arc<AppState> {
    let dir = temp_base();
    AppState::load_with_search(dir.path(), config, search).expect("测试用 AppState 应能加载")
}

/// 监听随机端口并把 app 挂上去，返回 base URL。
/// 带 ConnectInfo：限流用例靠「回环直连 + 伪造 X-Forwarded-For」模拟不同客户端。
async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>())
            .await
            .unwrap();
    });
    format!("http://{addr}")
}

/// 天气上游桩：固定返回真实录制的 fixture，并统计命中次数。
async fn weather_stub() -> (String, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let router = Router::new().route(
        "/weather",
        get(move || {
            let counter = counter.clone();
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                ([(header::CONTENT_TYPE, "application/json")], WEATHER_FIXTURE)
            }
        }),
    );
    (format!("{}/weather", serve(router).await), hits)
}

fn client() -> reqwest::Client {
    // 兼容路径应直接返回 200；自动跟随跳转会把意外的 301/302 误判成成功。
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(10)).build().unwrap()
}

async fn get_json(url: &str) -> (reqwest::StatusCode, Value, reqwest::header::HeaderMap) {
    let response = client().get(url).send().await.expect("本地服务应能连上");
    let status = response.status();
    let headers = response.headers().clone();
    let body: Value = response.json().await.expect("响应应是 JSON");
    (status, body, headers)
}

// ---------------------------------------------------------------- (a) 地名解析

#[tokio::test]
async fn place_resolution_hits_expected_entries() {
    let search = MockSearch::new(None);
    let state = state_with(search.clone(), test_config());

    // 输入、期望标准名、期望层级、期望匹配方式（None 表示不断言具体阶段）。
    let cases: &[(&str, &str, Level, Option<&str>)] = &[
        ("南岸区", "重庆市 南岸区", Level::District, Some("exact")),
        ("南岸", "重庆市 南岸区", Level::District, Some("exact")),
        ("nanan", "重庆市 南岸区", Level::District, Some("pinyin")),
        ("na", "重庆市 南岸区", Level::District, Some("pinyin")),
        ("cq", "重庆市", Level::Province, Some("pinyin")),
        ("山城", "重庆市", Level::Province, Some("exact")),
        ("渝", "重庆市", Level::Province, Some("exact")),
        ("重庆南岸", "重庆市 南岸区", Level::District, Some("exact")),
        // 空格在归一化阶段就去掉了，等价于「重庆南岸」。
        ("重庆 南岸", "重庆市 南岸区", Level::District, Some("exact")),
        ("长生桥", "重庆市 南岸区 长生桥镇", Level::Street, Some("exact")),
        ("长河湾", "重庆市 南岸区 长河湾", Level::Street, Some("exact")),
        ("changshengqiao", "重庆市 南岸区 长生桥镇", Level::Street, Some("pinyin")),
    ];

    for (query, standard_name, level, matched_by) in cases {
        let found = state.places.resolve(query).await.unwrap_or_else(|e| panic!("{query} 应命中：{e}"));
        assert_eq!(&found.entry.standard_name, standard_name, "{query} 的标准名");
        assert_eq!(found.entry.level, *level, "{query} 的层级");
        if let Some(expected) = matched_by {
            assert_eq!(&found.matched_by, expected, "{query} 的匹配方式");
        }
        assert!(found.entry.location_key.starts_with("weathercn:"), "{query} 必须是 weathercn 站");
    }
    assert_eq!(search.calls(), 0, "本地索引应全部命中，不应请求上游");
}

#[tokio::test]
async fn place_resolution_prefers_the_more_specific_level() {
    // 同名条目同时存在于 city 与 district 时，层级更具体者胜出。
    let entries = vec![
        PlaceEntry {
            standard_name: "测试省 南岸市".into(),
            aliases: vec!["南岸".into()],
            pinyin: vec!["nanan".into()],
            initials: vec!["na".into()],
            level: Level::City,
            parent: "测试省".into(),
            location_key: "weathercn:100000001".into(),
            latitude: 30.0,
            longitude: 107.0,
        },
        PlaceEntry {
            standard_name: "重庆市 南岸区".into(),
            aliases: vec!["南岸".into(), "南岸区".into()],
            pinyin: vec!["nanan".into(), "nananqu".into()],
            initials: vec!["na".into()],
            level: Level::District,
            parent: "重庆市".into(),
            location_key: "weathercn:101044000".into(),
            latitude: 29.542,
            longitude: 106.667,
        },
    ];
    assert_eq!(resolve_local(&entries, "南岸").unwrap().entry.level, Level::District);
    assert_eq!(resolve_local(&entries, "na").unwrap().entry.level, Level::District);

    // 真实索引里，更具体的街道级也优先于区级。
    let state = state_with(MockSearch::new(None), test_config());
    let street = state.places.resolve("重庆南岸长生桥").await.unwrap();
    assert_eq!(street.entry.level, Level::Street);
    assert_eq!(street.entry.standard_name, "重庆市 南岸区 长生桥镇");
}

// ---------------------------------------------------------------- (b) 归一化

#[tokio::test]
async fn place_normalizes_fullwidth_space_and_case() {
    let state = state_with(MockSearch::new(None), test_config());
    for query in ["　ＮａＮＡｎ　", " 南岸 ", "NaNAn", "NANAN", " 重庆　南岸 ", "南 岸 区"] {
        let found = state.places.resolve(query).await.unwrap_or_else(|e| panic!("{query:?} 应命中：{e}"));
        assert!(
            found.entry.standard_name.ends_with("南岸区"),
            "{query:?} 应解析到南岸区，实际 {}",
            found.entry.standard_name
        );
        assert_eq!(found.entry.level, Level::District);
    }
}

// ---------------------------------------------------------------- (c) 认不出 → 404

#[tokio::test]
async fn unknown_place_returns_404_not_found() {
    // 上游兜底也认不出：mock 返回 None。
    let state = state_with(MockSearch::new(None), test_config());
    let url = serve(app(state)).await;
    let (status, body, headers) = get_json(&format!("{url}/v1/weather?place=zzzz")).await;

    assert_eq!(status, reqwest::StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "not_found");
    assert!(body["error"]["message"].is_string());
    assert!(body["error"]["hint"].is_string());
    assert_eq!(headers["x-xishu-module"], "weather");
    assert_eq!(headers[header::CONTENT_TYPE], "application/json; charset=utf-8");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
}

#[tokio::test]
async fn upstream_search_is_used_once_and_written_back_to_memory() {
    let entry = PlaceEntry {
        standard_name: "重庆市 渝北区".into(),
        aliases: vec!["渝北区".into()],
        pinyin: vec!["yubei".into()],
        initials: vec!["yb".into()],
        level: Level::District,
        parent: "重庆市".into(),
        location_key: "weathercn:101040700".into(),
        latitude: 29.718,
        longitude: 106.631,
    };
    let search = MockSearch::new(Some(entry));
    let state = state_with(search.clone(), test_config());

    // 用 mock 只认得的写法，确保不命中本地索引。
    let found = state.places.resolve("zzzzzz").await.unwrap();
    assert_eq!(found.matched_by, "upstream");
    assert_eq!(found.confidence, 0.5);
    assert_eq!(found.entry.standard_name, "重庆市 渝北区");
    assert_eq!(search.calls(), 1);

    // 第二遍应命中写回内存的索引（也带上了原始查询别名），不再请求上游。
    let again = state.places.resolve("zzzzzz").await.unwrap();
    assert_eq!(again.matched_by, "exact");
    assert_eq!(again.entry.standard_name, "重庆市 渝北区");
    assert_eq!(search.calls(), 1, "上游只应被调用一次");
}

// ---------------------------------------------------------------- (d) 限流

/// 模拟「经回环反代进来、真实客户端写在 XFF 最后一跳」的请求。
async fn get_as(url: &str, forwarded_for: &str) -> (reqwest::StatusCode, Value, reqwest::header::HeaderMap) {
    let response = client()
        .get(url)
        .header("x-forwarded-for", forwarded_for)
        .send()
        .await
        .expect("本地服务应能连上");
    let status = response.status();
    let headers = response.headers().clone();
    let body: Value = response.json().await.expect("响应应是 JSON");
    (status, body, headers)
}

#[tokio::test]
async fn rate_limit_trips_on_the_extra_request() {
    let mut config = test_config();
    config.ratelimit.enabled = true;
    config.ratelimit.per_minute = 3;
    let url = serve(app(state_with(MockSearch::new(None), config))).await;

    for index in 1..=3 {
        let (status, body, _) = get_json(&format!("{url}/v1/time")).await;
        assert_eq!(status, reqwest::StatusCode::OK, "第 {index} 次应通过");
        assert!(body["iso"].is_string());
    }
    let (status, body, headers) = get_json(&format!("{url}/v1/time")).await;
    assert_eq!(status, reqwest::StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"]["code"], "rate_limited");
    assert!(headers.contains_key(header::RETRY_AFTER), "429 必须带 Retry-After");
    assert_eq!(headers["x-xishu-module"], "time");
}

#[tokio::test]
async fn rate_limit_is_per_module_and_never_leaks_data() {
    let mut config = test_config();
    config.ratelimit.enabled = true;
    config.ratelimit.per_minute = 30;
    config.ratelimit.per_module = [
        ("default".to_string(), 30u32),
        ("time".to_string(), 60),
        ("weather".to_string(), 20),
        ("quote".to_string(), 10),
        ("health".to_string(), 0),
    ]
    .into_iter()
    .collect();
    let url = serve(app(state_with(MockSearch::new(None), config))).await;
    let me = "198.51.100.23";

    // quote：10 次通过，第 11 次 429。
    for index in 1..=10 {
        let (status, body, _) = get_as(&format!("{url}/v1/quote?count=1"), me).await;
        assert_eq!(status, reqwest::StatusCode::OK, "第 {index} 次 quote 应通过：{body}");
        assert!(body["value"].is_string());
    }
    let (status, body, headers) = get_as(&format!("{url}/v1/quote?count=1"), me).await;
    assert_eq!(status, reqwest::StatusCode::TOO_MANY_REQUESTS, "第 11 次 quote 应被限流");
    // 只有错误体：连一个语录字段都不能带。
    let error = body.as_object().expect("429 应是 JSON 对象");
    assert_eq!(error.len(), 1, "429 只应有 error 字段：{body}");
    assert!(error.contains_key("error"));
    assert_eq!(body["error"]["code"], "rate_limited");
    assert_eq!(body["error"]["message"], "超出请求限制");
    assert_eq!(body["error"]["hint"], "请 1 分钟后再试");
    assert!(body.get("value").is_none() && body.get("from").is_none());
    assert_eq!(headers["x-xishu-module"], "quote");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    let retry_after: u64 = headers[header::RETRY_AFTER]
        .to_str()
        .expect("Retry-After 应是 ASCII")
        .parse()
        .expect("Retry-After 应是整数秒");
    assert!(retry_after >= 1, "Retry-After 应为正整数，实际 {retry_after}");

    // quote 打满后 time 不受影响（各自一个桶）。
    for index in 1..=3 {
        let (status, body, _) = get_as(&format!("{url}/v1/time?tz=Asia/Shanghai"), me).await;
        assert_eq!(status, reqwest::StatusCode::OK, "quote 限流不应影响 time（第 {index} 次）：{body}");
        assert_eq!(body["utc_offset_seconds"], 28800);
    }

    // 换一个来源 IP：自己的桶是满额度。
    let (status, body, _) = get_as(&format!("{url}/v1/quote?count=1"), "203.0.113.77").await;
    assert_eq!(status, reqwest::StatusCode::OK, "另一个 IP 不应被本机桶拖累：{body}");
}

#[tokio::test]
async fn health_is_never_rate_limited() {
    let mut config = test_config();
    config.ratelimit.enabled = true;
    config.ratelimit.per_minute = 1;
    config.ratelimit.per_module.insert("health".to_string(), 0);
    let url = serve(app(state_with(MockSearch::new(None), config))).await;

    for _ in 0..30 {
        let (status, body, _) = get_json(&format!("{url}/v1/health")).await;
        assert_eq!(status, reqwest::StatusCode::OK);
        assert_eq!(body["name_en"], "CyreneAPI");
    }
    // health 没吃掉额度：time 仍可用满 1 次。
    assert_eq!(get_json(&format!("{url}/v1/time")).await.0, reqwest::StatusCode::OK);
    assert_eq!(get_json(&format!("{url}/v1/time")).await.0, reqwest::StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn compat_path_shares_the_quote_bucket() {
    let mut config = test_config();
    config.ratelimit.enabled = true;
    config.ratelimit.per_minute = 30;
    config.ratelimit.per_module.insert("quote".to_string(), 2);
    let url = serve(app(state_with(MockSearch::new(None), config))).await;
    let me = "198.51.100.9";

    assert_eq!(get_as(&format!("{url}/v1/quote?count=1"), me).await.0, reqwest::StatusCode::OK);
    assert_eq!(get_as(&format!("{url}/api/v1/quote?count=1"), me).await.0, reqwest::StatusCode::OK);
    // 两条路径共用同一个桶：换到兼容路径也不能绕过。
    let (status, body, _) = get_as(&format!("{url}/api/v1/quote?count=1"), me).await;
    assert_eq!(status, reqwest::StatusCode::TOO_MANY_REQUESTS, "/api/v1/quote 不能变成绕过限流的后门");
    assert_eq!(body["error"]["code"], "rate_limited");
}

// ---------------------------------------------------------------- 静态落地页

/// 临时 base 目录：拷真的 `data/`（地名 + 语录），`www/` 由各用例自己造，
/// 这样落地页用例完全不依赖仓库里真实的 `www/`。
fn temp_base() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("创建临时目录");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::copy(base().join("data").join("places.jsonc"), data.join("places.jsonc"))
        .unwrap_or_else(|e| panic!("拷贝 data/places.jsonc 失败：{e}"));
    std::fs::copy(base().join("data").join("quotes.example.jsonc"), data.join("quotes.jsonc"))
        .unwrap_or_else(|e| panic!("拷贝 data/quotes.example.jsonc 失败：{e}"));
    dir
}

fn state_at(dir: &std::path::Path) -> Arc<AppState> {
    AppState::load_with_search(dir, test_config(), MockSearch::new(None))
        .expect("临时 base 应能加载 AppState")
}

/// 造一个最小可用的落地页：入口 HTML + 一个带 hash 的构建产物。
fn write_site(dir: &std::path::Path) {
    let www = dir.join("www");
    std::fs::create_dir_all(www.join("assets")).unwrap();
    std::fs::write(www.join("index.html"), "<!doctype html><title>昔枢</title><div id=app></div>").unwrap();
    std::fs::write(www.join("assets/app-3f9c1a.js"), "console.log('xishu');").unwrap();
}

#[tokio::test]
async fn landing_page_serves_index_assets_and_spa_fallback() {
    let dir = temp_base();
    write_site(dir.path());
    let url = serve(app(state_at(dir.path()))).await;

    // 入口页：200、text/html、no-cache、不带只有 API 才有的 X-Xishu-Module。
    let response = client().get(format!("{url}/")).send().await.unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    assert!(
        response.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/html"),
        "Content-Type 应是 text/html，实际 {:?}",
        response.headers()[header::CONTENT_TYPE]
    );
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-cache");
    assert!(response.headers().get("x-xishu-module").is_none(), "落地页不应带 X-Xishu-Module");
    assert!(response.text().await.unwrap().contains("昔枢"));

    // 真实文件直接返回；/assets/ 下的带 hash 产物常年缓存。
    let asset = client().get(format!("{url}/assets/app-3f9c1a.js")).send().await.unwrap();
    assert_eq!(asset.status(), reqwest::StatusCode::OK);
    assert_eq!(asset.headers()[header::CACHE_CONTROL], "public, max-age=31536000, immutable");
    assert!(asset.headers().get("x-xishu-module").is_none());
    assert!(asset.text().await.unwrap().contains("xishu"));

    // 前端路由：没有对应文件时回落 index.html，且仍按入口页处理（no-cache）。
    let spa = client().get(format!("{url}/docs/getting-started")).send().await.unwrap();
    assert_eq!(spa.status(), reqwest::StatusCode::OK);
    assert!(spa.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/html"));
    assert_eq!(spa.headers()[header::CACHE_CONTROL], "no-cache");
    assert!(spa.text().await.unwrap().contains("昔枢"));
}

#[tokio::test]
async fn missing_www_returns_json_404_without_panicking() {
    // 完全没有 www/：根路径与任意前端路由都必须给统一 JSON 错误体，而不是 panic 或空 500。
    let dir = temp_base();
    let url = serve(app(state_at(dir.path()))).await;

    for path in ["/", "/docs/getting-started"] {
        let (status, body, headers) = get_json(&format!("{url}{path}")).await;
        assert_eq!(status, reqwest::StatusCode::NOT_FOUND, "{path} 应 404");
        assert_eq!(body["error"]["code"], "not_found", "{path}");
        assert!(body["error"]["message"].is_string());
        assert!(body["error"]["hint"].is_string());
        assert_eq!(headers[header::CONTENT_TYPE], "application/json; charset=utf-8", "{path}");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store", "{path}");
        assert!(headers.get("x-xishu-module").is_none(), "{path} 不应带 X-Xishu-Module");
    }

    // www/ 存在但没有 index.html：同样回落 JSON 错误体，不 panic。
    std::fs::create_dir_all(dir.path().join("www/assets")).unwrap();
    let url = serve(app(state_at(dir.path()))).await;
    let (status, body, _) = get_json(&format!("{url}/")).await;
    assert_eq!(status, reqwest::StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "not_found");
}

#[tokio::test]
async fn api_stays_untouched_with_or_without_landing_page() {
    for with_www in [true, false] {
        let dir = temp_base();
        if with_www {
            write_site(dir.path());
        }
        let url = serve(app(state_at(dir.path()))).await;

        let (status, health, headers) = get_json(&format!("{url}/v1/health")).await;
        assert_eq!(status, reqwest::StatusCode::OK, "with_www={with_www}");
        assert_eq!(health["name_en"], "CyreneAPI");
        assert_eq!(headers["x-xishu-module"], "health");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");

        let (status, quote, headers) = get_json(&format!("{url}/api/v1/quote?count=1")).await;
        assert_eq!(status, reqwest::StatusCode::OK, "with_www={with_www}");
        assert_eq!(quote.as_object().unwrap().len(), 5);
        assert_eq!(headers["x-xishu-module"], "quote");
        assert_eq!(headers[header::CONTENT_TYPE], "application/json; charset=utf-8");

        // 只有前缀、结尾斜线或没注册的接口，都不能被 SPA 的 index.html 顶掉。
        for path in ["/v1", "/v1/", "/api/v1", "/api/v1/", "/v1/does-not-exist", "/api/v1/does-not-exist"] {
            let (status, body, headers) = get_json(&format!("{url}{path}")).await;
            assert_eq!(status, reqwest::StatusCode::NOT_FOUND, "{path}, with_www={with_www}");
            assert_eq!(body["error"]["code"], "not_found");
            assert_eq!(headers["x-xishu-module"], "unknown");
            assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        }
        for (path, module) in [("/v1/time", "time"), ("/api/v1/classroom/groups", "classroom")] {
            let response = client().post(format!("{url}{path}")).send().await.unwrap();
            assert_eq!(response.status(), reqwest::StatusCode::METHOD_NOT_ALLOWED, "{path}");
            assert_eq!(response.headers()["x-xishu-module"], module);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            let body: Value = response.json().await.unwrap();
            assert_eq!(body["error"]["code"], "bad_request");
        }
    }
}

// ---------------------------------------------------------------- (e) 兼容路径

#[tokio::test]
async fn compat_quote_path_matches_v1() {
    let state = state_with(MockSearch::new(None), test_config());
    // 分类不硬编码：语录数据换成别的分类集合时，用例自动跟随数据里的前两个分类。
    let categories: Vec<String> = state.quotes.read().unwrap().keys().take(2).cloned().collect();
    assert!(categories.len() >= 2, "测试数据应至少有两个分类，实际 {categories:?}");
    let url = serve(app(state)).await;
    let single = q(&[("count", "1"), ("daily", "1"), ("category", categories[0].as_str())]);

    // daily=1 同一天同一分类确定性出句，可直接比对正文。
    let (status_v1, v1, _) = get_json(&format!("{url}/v1/quote?{single}")).await;
    let (status_compat, compat, headers) = get_json(&format!("{url}/api/v1/quote?{single}")).await;
    assert_eq!(status_v1, reqwest::StatusCode::OK);
    assert_eq!(status_compat, reqwest::StatusCode::OK);
    assert_eq!(v1, compat, "兼容路径必须与 /v1/quote 完全一致（不是跳转）");
    assert_eq!(headers["x-xishu-module"], "quote");

    // 普通随机请求：形状一致（对象 + 固定字段），count>1 为数组。
    let (_, one, _) = get_json(&format!("{url}/v1/quote?count=1")).await;
    let keys: Vec<&str> = one.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys.len(), 5, "count=1 返回对象且只有 5 个字段：{keys:?}");
    for field in ["value", "from", "author", "category", "source"] {
        assert!(one.get(field).is_some(), "缺少字段 {field}");
    }
    assert_eq!(one["source"], "CyreneAPI");

    let (_, many_v1, _) = get_json(&format!("{url}/v1/quote?count=2")).await;
    let (_, many_compat, _) = get_json(&format!("{url}/api/v1/quote?count=2")).await;
    assert!(many_v1.is_array() && many_compat.is_array());
    assert_eq!(many_v1.as_array().unwrap().len(), 2);
    assert_eq!(many_compat.as_array().unwrap().len(), 2);
    for quote in many_v1.as_array().unwrap() {
        assert_eq!(quote.as_object().unwrap().len(), 5);
        assert!(!quote["value"].as_str().unwrap().is_empty());
    }

    // 重复与逗号分隔的 category 等价。
    let repeated_query = q(&[("category", categories[0].as_str()), ("category", categories[1].as_str()), ("count", "1"), ("daily", "1")]);
    let comma_category = format!("{},{}", categories[0], categories[1]);
    let comma_query = q(&[("category", comma_category.as_str()), ("count", "1"), ("daily", "1")]);
    let (status, repeated, _) = get_json(&format!("{url}/v1/quote?{repeated_query}")).await;
    let (status2, comma, _) = get_json(&format!("{url}/v1/quote?{comma_query}")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(status2, reqwest::StatusCode::OK);
    assert_eq!(repeated, comma);

    // 不存在的分类 → 404 not_found。
    let (status, body, _) = get_json(&format!("{url}/v1/quote?category=不存在")).await;
    assert_eq!(status, reqwest::StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "not_found");
}

#[tokio::test]
async fn quote_metadata_matches_catalog() {
    let state = state_with(MockSearch::new(None), test_config());
    let counts: std::collections::BTreeMap<String, usize> = {
        let quotes = state.quotes.read().unwrap();
        quotes.iter().map(|(category, list)| (category.clone(), list.len())).collect()
    };
    let expected: Vec<String> = counts.keys().cloned().collect();
    let expected_json = serde_json::json!(&expected);
    let total: usize = counts.values().sum();
    let url = serve(app(state.clone())).await;

    let (status, categories_body, headers) = get_json(&format!("{url}/v1/quote/categories")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(headers["x-xishu-module"], "quote");
    assert_eq!(categories_body["categories"], expected_json);
    assert_eq!(categories_body["total"].as_u64().unwrap() as usize, total);
    for category in &expected {
        assert_eq!(categories_body["counts"][category.as_str()].as_u64().unwrap() as usize, counts[category]);
    }

    let (status, count_body, _) = get_json(&format!("{url}/v1/quote/count")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(count_body["total"].as_u64().unwrap() as usize, total);
    assert_eq!(count_body["categories"][expected[0].as_str()].as_u64().unwrap() as usize, counts[&expected[0]]);

    let query = q(&[("category", expected[0].as_str())]);
    let one_body = assert_compat(&url, &format!("/quote/count?{query}")).await;
    assert_eq!(one_body["category"].as_str().unwrap(), expected[0]);
    assert_eq!(one_body["count"].as_u64().unwrap() as usize, counts[&expected[0]]);

    let (status, compat_categories, _) = get_json(&format!("{url}/api/v1/quote/categories")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(compat_categories, categories_body);

    let (status, body, _) = get_json(&format!("{url}/v1/quote/count?category=不存在")).await;
    assert_eq!(status, reqwest::StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "not_found");
}

#[tokio::test]
async fn daily_quote_is_per_ip_and_carries_daily_uuid() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;
    let me = "198.51.100.71";
    let path = "/v1/quote?count=1&daily=1";

    let (status, first, headers) = get_as(&format!("{url}{path}"), me).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    // 因人而异的内容只能私有缓存，不能 public。
    assert_eq!(headers[header::CACHE_CONTROL], "private, max-age=600");
    let uuid = first["daily_uuid"].as_str().expect("daily=1 必须带 daily_uuid");
    assert_eq!(uuid.len(), 36, "daily_uuid 应是 UUID 文本：{uuid}");
    let groups: Vec<&str> = uuid.split('-').collect();
    assert_eq!(groups.iter().map(|group| group.len()).collect::<Vec<_>>(), vec![8, 4, 4, 4, 12]);
    assert!(uuid.chars().filter(|ch| *ch != '-').all(|ch| ch.is_ascii_hexdigit()));

    // (a) 同 IP 同日两次：uuid 与整句完全一致。
    let (status, second, _) = get_as(&format!("{url}{path}"), me).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(second, first, "同 IP 同日必须拿到同一个 uuid 与同一句");
    assert_eq!(second["value"], first["value"]);

    // (b) 换 IP：uuid 必须换（句子池小，可能撞同一句，但 uuid 不会）。
    let (status, other, _) = get_as(&format!("{url}{path}"), "203.0.113.72").await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_ne!(other["daily_uuid"], first["daily_uuid"], "不同 IP 的 daily_uuid 必须不同");

    // count>1 时同一个 uuid，数组形状不变。
    let (status, many, headers) = get_as(&format!("{url}/v1/quote?count=2&daily=1"), me).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "private, max-age=600");
    let items = many.as_array().expect("count>1 应是数组");
    assert_eq!(items.len(), 2);
    for item in items {
        assert_eq!(item["daily_uuid"], uuid);
    }

    // 兼容路径同参数同 IP 与 /v1 完全一致。
    let (status, compat, _) = get_as(&format!("{url}/api/v1/quote?count=1&daily=1"), me).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(compat, first, "/api/v1/quote daily=1 应与 /v1/quote 完全一致");

    // (d) 非 daily 不带 daily_uuid，仍是 CyQuote 的 5 个字段。
    let (status, plain, headers) = get_as(&format!("{url}/v1/quote?count=1"), me).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert!(plain.get("daily_uuid").is_none(), "非 daily 不应出现 daily_uuid");
    assert_eq!(plain.as_object().unwrap().len(), 5);
    // 随机句不能被任何中间层缓存：nginx 只看 public/max-age，会把 60 秒内的所有人钉在同一句上。
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");

    // daily 的日期时区非法 → 400。
    let (status, body, _) = get_as(&format!("{url}/v1/quote?daily=1&tz=Mars/Base"), me).await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "bad_request");
}

// ---------------------------------------------------------------- (f) 天气

#[tokio::test]
async fn weather_maps_fixture_and_serves_cache() {
    let (upstream, hits) = weather_stub().await;
    let mut config = test_config();
    config.weather.upstream = upstream;
    let url = serve(app(state_with(MockSearch::new(None), config))).await;

    let (status, body, headers) = get_json(&format!("{url}/v1/weather?place=nanan&days=2")).await;
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    assert_eq!(headers[header::CACHE_CONTROL], "public, max-age=300");
    assert_eq!(headers["x-xishu-module"], "weather");

    assert_eq!(body["place"]["query"], "nanan");
    assert_eq!(body["place"]["standard_name"], "重庆市 南岸区");
    assert_eq!(body["place"]["location_key"], "weathercn:101044000");
    assert_eq!(body["place"]["matched_by"], "pinyin");
    assert_eq!(body["place"]["confidence"], 0.95);
    assert_eq!(body["place"]["latitude"], 29.542);
    assert_eq!(body["place"]["longitude"], 106.667);

    let current = &body["current"];
    assert_eq!(current["temperature"], 19.0);
    assert_eq!(current["feels_like"], 20.0);
    assert_eq!(current["humidity"], 83.0);
    assert_eq!(current["pressure"], 988.0);
    assert_eq!(current["weather_code"], "1");
    assert_eq!(current["weather_text"], "多云");
    assert_eq!(current["wind_direction"], 30.0);
    assert_eq!(current["wind_speed"], 3.0);
    assert_eq!(current["uv_index"], "1");
    assert_eq!(current["pub_time"], "2026-10-30T19:15:08+08:00");

    let daily = body["daily"].as_array().expect("daily 应是数组");
    assert_eq!(daily.len(), 2, "days=2 只应返回两天");
    assert_eq!(daily[0]["date"], "2026-10-30");
    assert_eq!(daily[0]["temp_high"], 20.0);
    assert_eq!(daily[0]["temp_low"], 16.0);
    assert_eq!(daily[0]["sunrise"], "2026-10-30T07:05:00+08:00");
    assert_eq!(daily[0]["sunset"], "2026-10-30T18:10:00+08:00");
    assert_eq!(daily[0]["precip_probability"], 0.0);
    assert_eq!(daily[0]["aqi"], 37.0);
    assert_eq!(daily[1]["date"], "2026-10-31");
    assert_eq!(daily[1]["temp_high"], 20.0);
    assert_eq!(daily[1]["temp_low"], 15.0);
    assert_eq!(daily[1]["aqi"], 36.0);
    assert!(body.get("raw").is_none(), "未传 raw=1 时不应返回 raw");

    assert_eq!(body["cached"], false);
    assert_eq!(hits.load(Ordering::SeqCst), 1, "首次请求应打一次上游");
    let first_fetched_at = body["fetched_at"].as_str().unwrap().to_string();
    assert!(first_fetched_at.ends_with("+08:00"), "fetched_at 应带时区偏移：{first_fetched_at}");

    // 第二次同 key：命中缓存，不再请求上游。
    let (status, again, _) = get_json(&format!("{url}/v1/weather?place=重庆市 南岸区&days=2")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(again["cached"], true);
    assert_eq!(again["fetched_at"], first_fetched_at);
    assert_eq!(again["current"], body["current"]);
    assert_eq!(hits.load(Ordering::SeqCst), 1, "缓存命中时不应再打上游");

    // days 改变会换 key，重新取上游。
    let (_, other_days, _) = get_json(&format!("{url}/v1/weather?place=nanan&days=1")).await;
    assert_eq!(other_days["daily"].as_array().unwrap().len(), 1);
    assert_eq!(other_days["cached"], false);
    assert_eq!(hits.load(Ordering::SeqCst), 2);

    // raw=1 时附带上游关键片段。
    let (_, with_raw, _) = get_json(&format!("{url}/v1/weather?place=nanan&days=1&raw=1")).await;
    assert!(with_raw["raw"]["current"].is_object());
    assert!(with_raw["raw"]["forecastDaily"].is_object());
}

#[tokio::test]
async fn weather_rejects_bad_parameters() {
    let (upstream, _) = weather_stub().await;
    let mut config = test_config();
    config.weather.upstream = upstream;
    let url = serve(app(state_with(MockSearch::new(None), config))).await;

    for query in ["", "?place=nanan&days=0", "?place=nanan&days=16", "?place=nanan&days=x", "?place=nanan&raw=2"] {
        let (status, body, _) = get_json(&format!("{url}/v1/weather{query}")).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "query {query:?}");
        assert_eq!(body["error"]["code"], "bad_request", "query {query:?}");
    }
}

// ---------------------------------------------------------------- 其余接口

#[tokio::test]
async fn time_almanac_and_openapi_shapes() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;

    let (status, time, headers) = get_json(&format!("{url}/v1/time?tz=Asia/Shanghai")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(headers["x-xishu-module"], "time");
    assert_eq!(time["timezone"], "Asia/Shanghai");
    assert_eq!(time["utc_offset_seconds"], 28800);
    assert!(time["timestamp"].as_i64().unwrap() > 0);
    assert!(time["iso"].as_str().unwrap().ends_with("+08:00"));
    assert_eq!(time.as_object().unwrap().len(), 8);

    // 时区改写 offset；非法时区 400。
    let (_, utc, _) = get_json(&format!("{url}/api/v1/time?tz=UTC")).await;
    assert_eq!(utc["utc_offset_seconds"], 0);
    let (status, body, _) = get_json(&format!("{url}/v1/time?tz=Mars/Base")).await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "bad_request");

    // almanac：默认时区的今天，农历/干支/节气都能算出来；宜忌一天不变，允许共享缓存。
    let (status, almanac, headers) = get_json(&format!("{url}/v1/almanac")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(headers["x-xishu-module"], "almanac");
    assert_eq!(headers[header::CACHE_CONTROL], "public, max-age=3600");
    assert_eq!(almanac["timezone"], "Asia/Shanghai");
    assert_eq!(almanac["source"], "lunar-rs");
    assert_eq!(almanac["weekday_zh"].as_str().unwrap().chars().count(), 3);
    assert!(almanac["lunar"]["text"].as_str().unwrap().contains("年"));

    // health 的模块状态。
    let (status, health, _) = get_json(&format!("{url}/v1/health")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(health["modules"]["time"], true);
    assert_eq!(health["modules"]["weather"], true);
    assert_eq!(health["modules"]["quote"], true);
    assert_eq!(health["modules"]["almanac"], true);
    assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));

    // openapi 静态文档可用且是 3.1。
    let (status, spec, headers) = get_json(&format!("{url}/v1/openapi.json")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "application/json; charset=utf-8");
    assert_eq!(spec["openapi"], "3.1.0");
    assert_eq!(spec["info"]["version"], env!("CARGO_PKG_VERSION"));
    for path in ["/v1/health", "/v1/time", "/v1/weather", "/v1/quote", "/v1/almanac", "/api/v1/quote"] {
        assert!(spec["paths"].get(path).is_some(), "OpenAPI 缺少 {path}");
    }
}

// ---------------------------------------------------------------- 第一批本地工具

/// 统一拼 query，避免手写百分号转义出错（中文、JSON 都能直接传）。
fn q(pairs: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new()).extend_pairs(pairs).finish()
}

/// 原样取字节：二维码是 SVG，不能走 `get_json`。
async fn get_bytes(url: &str) -> (reqwest::StatusCode, reqwest::header::HeaderMap, Vec<u8>) {
    let response = client().get(url).send().await.expect("本地服务应能连上");
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.bytes().await.expect("读取响应体").to_vec();
    (status, headers, body)
}

/// `/v1` 与 `/api/v1` 必须由同一个 handler 直接应答：状态码与正文完全一致。
async fn assert_compat(url: &str, path: &str) -> Value {
    let (status_v1, v1, _) = get_json(&format!("{url}/v1{path}")).await;
    let (status_compat, compat, headers) = get_json(&format!("{url}/api/v1{path}")).await;
    assert_eq!(status_v1, reqwest::StatusCode::OK, "/v1{path}");
    assert_eq!(status_compat, reqwest::StatusCode::OK, "/api/v1{path}");
    assert_eq!(v1, compat, "兼容路径正文必须与 /v1 完全一致：{path}");
    assert_eq!(headers[header::CONTENT_TYPE], "application/json; charset=utf-8");
    v1
}

/// 随机类接口不能逐字比对正文，只比对状态码、形状与公共字段。
async fn assert_compat_shape(url: &str, path: &str) -> Value {
    let (status_v1, v1, _) = get_json(&format!("{url}/v1{path}")).await;
    let (status_compat, compat, _) = get_json(&format!("{url}/api/v1{path}")).await;
    assert_eq!(status_v1, reqwest::StatusCode::OK, "/v1{path}");
    assert_eq!(status_compat, reqwest::StatusCode::OK, "/api/v1{path}");
    assert_eq!(v1.is_array(), compat.is_array(), "兼容路径的 JSON 形状必须一致：{path}");
    match (&v1, &compat) {
        (Value::Object(a), Value::Object(b)) => {
            let mut left: Vec<&String> = a.keys().collect();
            let mut right: Vec<&String> = b.keys().collect();
            left.sort();
            right.sort();
            assert_eq!(left, right, "对象字段集必须一致：{path}");
            assert_eq!(a.get("type"), b.get("type"), "随机类型必须一致：{path}");
        }
        (Value::Array(a), Value::Array(b)) => assert_eq!(a.len(), b.len(), "数组长度必须一致：{path}"),
        _ => {}
    }
    v1
}

async fn status_as(url: &str, forwarded_for: &str) -> reqwest::StatusCode {
    client()
        .get(url)
        .header("x-forwarded-for", forwarded_for)
        .send()
        .await
        .expect("本地服务应能连上")
        .status()
}

#[tokio::test]
async fn base64_tool_round_trips_and_rejects_invalid_input() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;
    let path = format!("/text/base64?{}", q(&[("mode", "encode"), ("text", "hello")]));
    let body = assert_compat(&url, &path).await;
    assert_eq!(body["mode"], "encode");
    assert_eq!(body["text"], "aGVsbG8=");
    assert_eq!(body["input_bytes"], 5);
    assert_eq!(body["output_bytes"], 8);

    // 中文按 UTF-8 编码；解码回到原文。
    let encoded = assert_compat(&url, &format!("/text/base64?{}", q(&[("text", "你好")]))).await;
    assert_eq!(encoded["text"], "5L2g5aW9");
    let decoded = assert_compat(&url, &format!("/text/base64?{}", q(&[("mode", "decode"), ("text", "5L2g5aW9")]))).await;
    assert_eq!(decoded["mode"], "decode");
    assert_eq!(decoded["text"], "你好");
    assert_eq!(decoded["input_bytes"], 8);
    assert_eq!(decoded["output_bytes"], 6);

    // 无填充的常见写法也接受。
    let unpadded = assert_compat(&url, &format!("/text/base64?{}", q(&[("mode", "decode"), ("text", "aGVsbG8")]))).await;
    assert_eq!(unpadded["text"], "hello");

    for (query, module) in [
        (q(&[("mode", "decode"), ("text", "@@@@")]), "text"),
        (q(&[("mode", "rotate")]), "text"),
        (String::new(), "text"),
    ] {
        let (status, body, headers) = get_json(&format!("{url}/v1/text/base64?{query}")).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "query={query:?}");
        assert_eq!(body["error"]["code"], "bad_request");
        assert_eq!(headers["x-xishu-module"], module);
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    }
}

#[tokio::test]
async fn hash_tool_matches_known_vectors() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;

    // 缺省 sha256，已知向量来自 FIPS 180-4 / RFC 1321。
    let body = assert_compat(&url, &format!("/text/hash?{}", q(&[("text", "abc")]))).await;
    assert_eq!(body["algo"], "sha256");
    assert_eq!(body["hex"], "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(body["input_bytes"], 3);

    let cases = [
        ("md5", "900150983cd24fb0d6963f7d28e17f72"),
        ("sha1", "a9993e364706816aba3e25717850c26c9cd0d89d"),
        ("sha256", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
    ];
    for (algo, expected) in cases {
        let body = assert_compat(&url, &format!("/text/hash?{}", q(&[("algo", algo), ("text", "abc")]))).await;
        assert_eq!(body["algo"], algo);
        assert_eq!(body["hex"], expected, "{algo}(\"abc\")");
    }

    // 算法名大小写不敏感；未知算法 400。
    let upper = assert_compat(&url, &format!("/text/hash?{}", q(&[("algo", "SHA256"), ("text", "abc")]))).await;
    assert_eq!(upper["algo"], "sha256");
    for query in [q(&[("algo", "crc32"), ("text", "abc")]), q(&[("algo", "sha256")])] {
        let (status, body, _) = get_json(&format!("{url}/v1/text/hash?{query}")).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "query={query:?}");
        assert_eq!(body["error"]["code"], "bad_request");
    }
}

#[tokio::test]
async fn json_convert_formats_and_reports_line_column() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;
    let source = r#"{"b":1,"a":[2,3],"中文":"值"}"#;

    // 默认 indent=2，且保留键序。
    let body = assert_compat(&url, &format!("/convert/json?{}", q(&[("text", source)]))).await;
    assert_eq!(body["indent"], 2);
    assert_eq!(body["json"], "{\n  \"b\": 1,\n  \"a\": [\n    2,\n    3\n  ],\n  \"中文\": \"值\"\n}");
    assert_eq!(body["input_bytes"], source.len());
    assert_eq!(body["output_bytes"], body["json"].as_str().unwrap().len());

    // indent=0 压缩成单行；indent=4 四空格。
    let compact = assert_compat(&url, &format!("/convert/json?{}", q(&[("text", source), ("indent", "0")]))).await;
    assert_eq!(compact["json"], source);
    let four = assert_compat(&url, &format!("/convert/json?{}", q(&[("text", "{\"a\":1}"), ("indent", "4")]))).await;
    assert_eq!(four["json"], "{\n    \"a\": 1\n}");

    // 非法 JSON：400 + 行列号，且绝不回显原文。
    let bad = r#"{"a":}"#;
    let (status, body, headers) = get_json(&format!("{url}/v1/convert/json?{}", q(&[("text", bad)]))).await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "bad_request");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains("第 1 行"), "错误信息应带行号：{message}");
    assert!(message.contains("列"), "错误信息应带列号：{message}");
    assert!(!message.contains(bad), "错误信息不得回显原文：{message}");
    assert_eq!(headers["x-xishu-module"], "convert");

    // 多行错误定位到第二行。
    let multiline = "{\n  \"a\": 1,\n}";
    let (status, body, _) = get_json(&format!("{url}/v1/convert/json?{}", q(&[("text", multiline)]))).await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST);
    assert!(body["error"]["message"].as_str().unwrap().contains("第 3 行"));

    for query in [q(&[("text", "{}"), ("indent", "9")]), String::new()] {
        let (status, body, _) = get_json(&format!("{url}/v1/convert/json?{query}")).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "query={query:?}");
        assert_eq!(body["error"]["code"], "bad_request");
    }
}

#[tokio::test]
async fn time_convert_reports_both_sides() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;
    let query = q(&[("from", "Asia/Shanghai"), ("to", "America/New_York"), ("at", "2026-10-30T12:00:00+08:00")]);
    let body = assert_compat(&url, &format!("/time/convert?{query}")).await;

    assert_eq!(body["timestamp"], 1793332800);
    assert_eq!(body["from"]["timezone"], "Asia/Shanghai");
    assert_eq!(body["from"]["iso"], "2026-10-30T12:00:00+08:00");
    assert_eq!(body["from"]["offset"], "+08:00");
    assert_eq!(body["from"]["utc_offset_seconds"], 28800);
    assert_eq!(body["from"]["weekday"], "Friday");
    assert_eq!(body["from"]["weekday_zh"], "星期五");
    assert_eq!(body["from"]["date"], "2026-10-30");
    assert_eq!(body["from"]["local_time"], "12:00:00");
    // 纽约仍在夏令时（EDT，-04:00）。
    assert_eq!(body["to"]["iso"], "2026-10-30T00:00:00-04:00");
    assert_eq!(body["to"]["offset"], "-04:00");
    assert_eq!(body["to"]["utc_offset_seconds"], -14400);
    assert_eq!(body["to"]["local_time"], "00:00:00");
    assert_eq!(body["same_offset"], false);

    // Unix 秒与 RFC3339 指向同一时刻。
    let epoch = assert_compat(&url, &format!("/time/convert?{}", q(&[("from", "UTC"), ("to", "Asia/Tokyo"), ("at", "1793332800")]))).await;
    assert_eq!(epoch["timestamp"], 1793332800);
    assert_eq!(epoch["from"]["iso"], "2026-10-30T04:00:00+00:00");
    assert_eq!(epoch["to"]["iso"], "2026-10-30T13:00:00+09:00");
    assert_eq!(epoch["to"]["weekday_zh"], "星期五");

    // 缺省 at 用当前时刻；缺省 from 用服务端 default_tz。
    let now = assert_compat(&url, &format!("/time/convert?{}", q(&[("to", "UTC")]))).await;
    assert!(now["timestamp"].as_i64().unwrap() > 0);
    assert_eq!(now["from"]["timezone"], "Asia/Shanghai");

    for query in [
        q(&[("from", "Mars/Base"), ("to", "UTC")]),
        q(&[("from", "Asia/Shanghai")]),
        q(&[("from", "Asia/Shanghai"), ("to", "America/New_York"), ("at", "昨天")]),
    ] {
        let (status, body, _) = get_json(&format!("{url}/v1/time/convert?{query}")).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "query={query:?}");
        assert_eq!(body["error"]["code"], "bad_request");
    }
}

#[tokio::test]
async fn date_diff_supports_days_weeks_hours() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;
    let base = [("from", "2026-01-01"), ("to", "2026-10-30")];

    let days = assert_compat(&url, &format!("/misc/date-diff?{}", q(&base))).await;
    assert_eq!(days["unit"], "days");
    assert_eq!(days["value"], 302);
    assert_eq!(days["days"], 302);
    assert_eq!(days["same_day"], false);
    assert_eq!(days["weekday_from"], "Thursday");
    assert_eq!(days["weekday_to"], "Friday");

    let weeks = assert_compat(&url, &format!("/misc/date-diff?{}", q(&[("from", "2026-01-01"), ("to", "2026-10-30"), ("unit", "weeks")]))).await;
    assert_eq!(weeks["unit"], "weeks");
    assert_eq!(weeks["value"], 43);
    assert_eq!(weeks["days"], 302);

    let hours = assert_compat(&url, &format!("/misc/date-diff?{}", q(&[("from", "2026-01-01"), ("to", "2026-10-30"), ("unit", "hours")]))).await;
    assert_eq!(hours["unit"], "hours");
    assert_eq!(hours["value"], 7248);

    // 反向为负；同日为 0。
    let reversed = assert_compat(&url, &format!("/misc/date-diff?{}", q(&[("from", "2026-10-30"), ("to", "2026-01-01")]))).await;
    assert_eq!(reversed["value"], -302);
    assert_eq!(reversed["same_day"], false);
    let same = assert_compat(&url, &format!("/misc/date-diff?{}", q(&[("from", "2026-10-30"), ("to", "2026-10-30")]))).await;
    assert_eq!(same["value"], 0);
    assert_eq!(same["same_day"], true);

    for query in [
        q(&[("from", "2026-01-01"), ("to", "2026-1-32")]),
        q(&[("from", "2026/01/01"), ("to", "2026-10-30")]),
        q(&[("from", "2026-01-01")]),
        q(&[("from", "2026-01-01"), ("to", "2026-10-30"), ("unit", "minutes")]),
    ] {
        let (status, body, _) = get_json(&format!("{url}/v1/misc/date-diff?{query}")).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "query={query:?}");
        assert_eq!(body["error"]["code"], "bad_request");
    }
}

#[tokio::test]
async fn random_tool_covers_int_string_uuid() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;

    // 缺省 int 1..100，count=1 返回对象。
    let body = assert_compat_shape(&url, "/misc/random").await;
    assert_eq!(body["type"], "int");
    let value = body["value"].as_i64().unwrap();
    assert!((1..=100).contains(&value), "默认区间应是 1..=100，实际 {value}");

    // 闭区间边界可相等。
    let fixed = assert_compat(&url, &format!("/misc/random?{}", q(&[("type", "int"), ("min", "7"), ("max", "7")]))).await;
    assert_eq!(fixed["value"], 7);
    let negative = assert_compat(&url, &format!("/misc/random?{}", q(&[("type", "int"), ("min", "-5"), ("max", "-5")]))).await;
    assert_eq!(negative["value"], -5);

    // 字符串默认长度 16；指定长度时按长度出，字符集是字母+数字。
    let text = assert_compat_shape(&url, &format!("/misc/random?{}", q(&[("type", "string")]))).await;
    assert_eq!(text["type"], "string");
    assert_eq!(text["value"].as_str().unwrap().chars().count(), 16);
    let long = assert_compat_shape(&url, &format!("/misc/random?{}", q(&[("type", "string"), ("length", "24")]))).await;
    let value = long["value"].as_str().unwrap();
    assert_eq!(value.chars().count(), 24);
    assert!(value.chars().all(|ch| ch.is_ascii_alphanumeric()), "只应出现字母和数字：{value}");

    // UUID v4 形状：8-4-4-4-12，版本位 4，变体位 8/9/a/b。
    let uuid = assert_compat_shape(&url, &format!("/misc/random?{}", q(&[("type", "uuid")]))).await;
    let value = uuid["value"].as_str().unwrap();
    let groups: Vec<&str> = value.split('-').collect();
    assert_eq!(groups.iter().map(|g| g.len()).collect::<Vec<_>>(), vec![8, 4, 4, 4, 12], "{value}");
    assert_eq!(groups[2].as_bytes()[0], b'4', "UUID 版本位应为 4：{value}");
    assert!(matches!(groups[3].as_bytes()[0], b'8' | b'9' | b'a' | b'b'), "UUID 变体位不对：{value}");

    // count>1 返回数组。
    let many = assert_compat_shape(&url, &format!("/misc/random?{}", q(&[("type", "uuid"), ("count", "20")]))).await;
    let items = many.as_array().expect("count>1 应是数组");
    assert_eq!(items.len(), 20);
    assert!(items.iter().all(|item| item["type"] == "uuid" && item["value"].as_str().unwrap().len() == 36));

    for query in [
        q(&[("type", "float")]),
        q(&[("type", "int"), ("min", "10"), ("max", "1")]),
        q(&[("type", "int"), ("min", "x")]),
        q(&[("count", "0")]),
        q(&[("count", "21")]),
        q(&[("type", "string"), ("length", "0")]),
    ] {
        let (status, body, _) = get_json(&format!("{url}/v1/misc/random?{query}")).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "query={query:?}");
        assert_eq!(body["error"]["code"], "bad_request");
    }
}

#[tokio::test]
async fn qrcode_tool_serves_svg_with_cache_header() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;
    let path = format!("/image/qrcode?{}", q(&[("text", "https://api.cyrene.hk/v1/health"), ("size", "512")]));
    let (status, headers, bytes) = get_bytes(&format!("{url}/v1{path}")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "image/svg+xml; charset=utf-8");
    assert_eq!(headers[header::CACHE_CONTROL], "public, max-age=3600");
    assert_eq!(headers["x-xishu-module"], "image");
    let svg = String::from_utf8(bytes.clone()).expect("SVG 应是 UTF-8");
    assert!(svg.starts_with("<svg "), "响应应以 <svg 开头：{}", &svg[..60.min(svg.len())]);
    assert!(svg.contains("width=\"512\""), "size 应落到 width 属性");
    assert!(svg.contains("height=\"512\""));
    assert!(svg.contains("shape-rendering=\"crispEdges\""));
    assert!(svg.trim_end().ends_with("</svg>"));
    assert!(svg.contains("<path d=\"M4 4"), "应带 4 模块静默区");

    // 同一参数必须给出同样字节，兼容路径不是重定向而是同一 handler。
    let (status, headers, compat) = get_bytes(&format!("{url}/api/v1{path}")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "image/svg+xml; charset=utf-8");
    assert_eq!(compat, bytes, "/api/v1 与 /v1 的 SVG 应完全一致");

    // 512 字节可在上限内，513 字节 400。
    let ok_text = "a".repeat(512);
    let (status, _, _) = get_bytes(&format!("{url}/v1/image/qrcode?{}", q(&[("text", ok_text.as_str())]))).await;
    assert_eq!(status, reqwest::StatusCode::OK, "512 字节应可编码");
    let too_long = "a".repeat(513);
    let (status, body, headers) = get_json(&format!("{url}/v1/image/qrcode?{}", q(&[("text", too_long.as_str())]))).await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "bad_request");
    assert_eq!(headers[header::CONTENT_TYPE], "application/json; charset=utf-8", "错误体仍应是 JSON");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");

    for query in [
        q(&[("text", "hello"), ("size", "511")]),
        q(&[("text", "hello"), ("size", "2049")]),
        q(&[("text", "hello"), ("size", "abc")]),
        q(&[("text", "hello"), ("format", "png")]),
        String::new(),
    ] {
        let (status, body, _) = get_json(&format!("{url}/v1/image/qrcode?{query}")).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "query={query:?}");
        assert_eq!(body["error"]["code"], "bad_request");
    }
}

#[tokio::test]
async fn qrcode_theme_keeps_default_bytes_and_paints_cyrene_gradient() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;
    let base = q(&[("text", "https://api.cyrene.hk/v1/health"), ("size", "512")]);

    // 缺省与显式 theme=default 必须逐字节相同，且仍是原来的白底黑码。
    let (status, headers, plain) = get_bytes(&format!("{url}/v1/image/qrcode?{base}")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    let explicit_query = q(&[("text", "https://api.cyrene.hk/v1/health"), ("size", "512"), ("theme", "default")]);
    let (status, _, explicit) = get_bytes(&format!("{url}/v1/image/qrcode?{explicit_query}")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(plain, explicit, "theme 缺省与 theme=default 必须逐字节相同");
    let svg = String::from_utf8(plain).expect("SVG 应是 UTF-8");
    assert!(svg.contains("fill=\"#ffffff\""), "default 仍是白底：{svg}");
    assert!(svg.contains("fill=\"#000000\""), "default 仍是黑码：{svg}");
    assert!(!svg.contains("linearGradient"), "default 不应出现渐变：{svg}");
    assert!(svg.contains("<path d=\"M4 4"), "default 应保留 4 模块静默区");
    assert_eq!(headers[header::CONTENT_TYPE], "image/svg+xml; charset=utf-8");

    // cyrene：白底不动，码点 path 本身用渐变；<defs> 里是 90deg 的桃粉→天蓝。
    let themed_query = q(&[("text", "https://api.cyrene.hk/v1/health"), ("size", "512"), ("theme", "cyrene")]);
    let (status, headers, bytes) = get_bytes(&format!("{url}/v1/image/qrcode?{themed_query}")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "image/svg+xml; charset=utf-8");
    assert_eq!(headers[header::CACHE_CONTROL], "public, max-age=3600");
    let themed = String::from_utf8(bytes).expect("SVG 应是 UTF-8");
    assert!(
        themed.contains("<defs><linearGradient id=\"cyrene\" x1=\"0.00\" y1=\"0.50\" x2=\"1.00\" y2=\"0.50\">"),
        "cyrene 缺省（angle=90）应是水平渐变：{themed}"
    );
    for stop in ["<stop offset=\"0\" stop-color=\"#ff3fc0\"/>", "<stop offset=\"1\" stop-color=\"#4a9af0\"/>"] {
        assert!(themed.contains(stop), "cyrene 缺少色标 {stop}：{themed}");
    }
    assert!(!themed.contains("#8e6d9d"), "灰紫中间色已移除：{themed}");
    assert!(themed.contains("<rect width=\"100%\" height=\"100%\" fill=\"#ffffff\"/>"), "cyrene 背景必须仍是纯白：{themed}");
    assert!(themed.contains("fill=\"url(#cyrene)\""), "码点应引用渐变：{themed}");
    assert!(!themed.contains("fill=\"url(#cyrene)\"/><path"), "渐变不能铺在背景 rect 上：{themed}");
    assert!(!themed.contains("#1b1b2f"), "白底方案里不该再有深灰蓝码点：{themed}");
    assert!(themed.contains("<path d=\"M4 4"), "cyrene 仍应保留 4 模块静默区");

    // 非法 theme → 400，且 CORS 头照样在。
    let bad_query = q(&[("text", "hi"), ("theme", "abc")]);
    let (status, body, headers) = get_json(&format!("{url}/v1/image/qrcode?{bad_query}")).await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "bad_request");
    assert_eq!(headers[header::CONTENT_TYPE], "application/json; charset=utf-8");
    assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
}

/// 静默区 margin：只在 cyrene 主题下生效，512 默认与显式 4 逐字节一致，2 会把码点挪到 M2。
#[tokio::test]
async fn qrcode_margin_moves_the_quiet_zone() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;

    let implicit = q(&[("text", "hello"), ("size", "512"), ("theme", "cyrene")]);
    let explicit = q(&[("text", "hello"), ("size", "512"), ("theme", "cyrene"), ("margin", "4")]);
    let (_, _, left) = get_bytes(&format!("{url}/v1/image/qrcode?{implicit}")).await;
    let (_, _, right) = get_bytes(&format!("{url}/v1/image/qrcode?{explicit}")).await;
    assert_eq!(left, right, "margin=4 必须与缺省输出逐字节相同");
    assert!(String::from_utf8(left).unwrap().contains("<path d=\"M4 4"), "静默区应仍是 4 模块");

    let tight = q(&[("text", "hello"), ("size", "512"), ("theme", "cyrene"), ("margin", "2")]);
    let (_, _, bytes) = get_bytes(&format!("{url}/v1/image/qrcode?{tight}")).await;
    let svg = String::from_utf8(bytes).unwrap();
    assert!(svg.contains("<path d=\"M2 2"), "margin=2 时码点应从 M2 开始：{svg}");

    // default 主题无视 margin：输出不变。
    let plain = q(&[("text", "hello"), ("size", "512")]);
    let with_margin = q(&[("text", "hello"), ("size", "512"), ("margin", "2")]);
    let (_, _, left) = get_bytes(&format!("{url}/v1/image/qrcode?{plain}")).await;
    let (_, _, right) = get_bytes(&format!("{url}/v1/image/qrcode?{with_margin}")).await;
    assert_eq!(left, right, "theme=default 不应受 margin 影响");

    // 越界或写错一律 400（default 主题也照样校验，不悄悄吞掉写错的参数）。
    for (bad, theme) in [("0", "cyrene"), ("9", "cyrene"), ("-2", "cyrene"), ("abc", "cyrene"), ("0", "default")] {
        let (status, body, _) = get_json(&format!(
            "{url}/v1/image/qrcode?{}",
            q(&[("text", "hello"), ("theme", theme), ("margin", bad)])
        ))
        .await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "margin={bad} theme={theme}");
        assert_eq!(body["error"]["code"], "bad_request", "margin={bad} theme={theme}");
        assert!(body["error"]["hint"].as_str().unwrap().contains("1–8"), "margin={bad} theme={theme}");
    }
}

#[tokio::test]
async fn qrcode_angle_controls_gradient_direction() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;

    // angle=90 就是缺省的从左到右：与不传 angle 逐字节相同。
    let plain = q(&[("text", "hello"), ("size", "512"), ("theme", "cyrene")]);
    let with_default = q(&[("text", "hello"), ("size", "512"), ("theme", "cyrene"), ("angle", "90")]);
    let (_, _, left) = get_bytes(&format!("{url}/v1/image/qrcode?{plain}")).await;
    let (_, _, right) = get_bytes(&format!("{url}/v1/image/qrcode?{with_default}")).await;
    assert_eq!(left, right, "angle=90 必须与缺省输出逐字节相同");

    // 45 = 左下到右上：x1=0.15 y1=0.85 x2=0.85 y2=0.15（sin/cos ≈ 0.7071）。
    let angled = q(&[("text", "hello"), ("size", "512"), ("theme", "cyrene"), ("angle", "45")]);
    let (_, _, bytes) = get_bytes(&format!("{url}/v1/image/qrcode?{angled}")).await;
    let svg = String::from_utf8(bytes).expect("SVG 应是 UTF-8");
    assert!(
        svg.contains("x1=\"0.15\" y1=\"0.85\" x2=\"0.85\" y2=\"0.15\""),
        "angle=45 的起止点应是 0.15/0.85/0.85/0.15：{svg}"
    );

    // default 主题无视 angle：输出仍与不带 angle 时逐字节相同。
    let plain_default = q(&[("text", "hello"), ("size", "512")]);
    let with_angle = q(&[("text", "hello"), ("size", "512"), ("angle", "45")]);
    let (_, _, left) = get_bytes(&format!("{url}/v1/image/qrcode?{plain_default}")).await;
    let (_, _, right) = get_bytes(&format!("{url}/v1/image/qrcode?{with_angle}")).await;
    assert_eq!(left, right, "theme=default 不应受 angle 影响");

    // 非法角度一律 400。
    for bad in ["-1", "361", "999", "abc", "90.5"] {
        let (status, body, _) = get_json(&format!(
            "{url}/v1/image/qrcode?{}",
            q(&[("text", "hello"), ("theme", "cyrene"), ("angle", bad)])
        ))
        .await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "angle={bad}");
        assert_eq!(body["error"]["code"], "bad_request", "angle={bad}");
        assert!(body["error"]["hint"].as_str().unwrap().contains("90 是从左到右"), "angle={bad}");
    }
}

#[tokio::test]
async fn district_resolves_locally_and_filters_by_level() {
    let search = MockSearch::new(None);
    let url = serve(app(state_with(search.clone(), test_config()))).await;

    let body = assert_compat(&url, &format!("/district?{}", q(&[("query", "南岸")]))).await;
    assert_eq!(body["query"], "南岸");
    assert_eq!(body["standard_name"], "重庆市 南岸区");
    assert_eq!(body["level"], "district");
    assert_eq!(body["parent"], "重庆市");
    assert_eq!(body["location_key"], "weathercn:101044000");
    assert_eq!(body["latitude"], 29.542);
    assert_eq!(body["longitude"], 106.667);
    assert_eq!(body["matched_by"], "exact");
    assert_eq!(body["confidence"], 1.0);
    assert!(body["aliases"].as_array().unwrap().iter().any(|alias| alias == "南岸"));
    assert!(body["pinyin"].as_array().unwrap().iter().any(|pinyin| pinyin == "nanan"));
    assert!(body["initials"].as_array().unwrap().iter().any(|initials| initials == "na"));

    // 街道级与拼音都能命中。
    let street = assert_compat(&url, &format!("/district?{}", q(&[("query", "长生桥")]))).await;
    assert_eq!(street["standard_name"], "重庆市 南岸区 长生桥镇");
    assert_eq!(street["level"], "street");
    assert_eq!(street["location_key"], "weathercn:101044000");
    let pinyin = assert_compat(&url, &format!("/district?{}", q(&[("query", "nanan"), ("level", "district")]))).await;
    assert_eq!(pinyin["standard_name"], "重庆市 南岸区");

    // level 过滤候选集：区级条目不会在 city / province 层出现。
    for level in ["city", "province"] {
        let (status, body, headers) = get_json(&format!("{url}/v1/district?{}", q(&[("query", "南岸"), ("level", level)]))).await;
        assert_eq!(status, reqwest::StatusCode::NOT_FOUND, "level={level}");
        assert_eq!(body["error"]["code"], "not_found");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(headers["x-xishu-module"], "district");
    }

    // 认不出 404，且绝不请求上游。
    let (status, body, _) = get_json(&format!("{url}/v1/district?{}", q(&[("query", "zzzzzz")]))).await;
    assert_eq!(status, reqwest::StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "not_found");
    assert!(body["error"]["hint"].as_str().unwrap().contains("不走上游"));
    // 港澳台与海外同样 404。
    let (status, body, _) = get_json(&format!("{url}/v1/district?{}", q(&[("query", "香港")]))).await;
    assert_eq!(status, reqwest::StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "not_found");
    assert_eq!(search.calls(), 0, "district 绝不能走上游兜底");

    for query in [q(&[("query", "南岸"), ("level", "country")]), q(&[("level", "district")]), q(&[("query", "  ")])] {
        let (status, body, _) = get_json(&format!("{url}/v1/district?{query}")).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "query={query:?}");
        assert_eq!(body["error"]["code"], "bad_request");
    }

    // 工具类接口统一 no-store（没有「限时有效」的语义，交给中间层缓存只会端旧数据）。
    let (_, _, headers) = get_json(&format!("{url}/v1/district?{}", q(&[("query", "南岸")]))).await;
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
}

#[tokio::test]
async fn new_tools_are_rate_limited_per_module() {
    let cases: Vec<(String, &str)> = vec![
        (format!("/v1/text/base64?{}", q(&[("text", "hi")])), "text"),
        (format!("/v1/text/hash?{}", q(&[("text", "hi")])), "text"),
        (format!("/v1/convert/json?{}", q(&[("text", "{}")])), "convert"),
        (format!("/v1/time/convert?{}", q(&[("to", "UTC")])), "time"),
        (format!("/v1/misc/date-diff?{}", q(&[("from", "2026-01-01"), ("to", "2026-01-02")])), "misc"),
        (format!("/v1/misc/random?{}", q(&[("type", "int")])), "misc"),
        (format!("/v1/image/qrcode?{}", q(&[("text", "hi")])), "image"),
        (format!("/v1/district?{}", q(&[("query", "南岸")])), "district"),
        (format!("/v1/text/count?{}", q(&[("text", "hi")])), "text"),
        (format!("/v1/convert/units?{}", q(&[("value", "1"), ("from", "m"), ("to", "km")])), "convert"),
        (format!("/v1/pinyin?{}", q(&[("text", "你好")])), "pinyin"),
        (format!("/v1/color?{}", q(&[("value", "red")])), "color"),
        (format!("/v1/almanac?{}", q(&[("date", "2026-10-30")])), "almanac"),
    ];

    for (path, module) in cases {
        let mut config = test_config();
        config.ratelimit.enabled = true;
        config.ratelimit.per_minute = 30;
        config.ratelimit.per_module = [("default".to_string(), 30u32), (module.to_string(), 2)]
            .into_iter()
            .collect();
        let url = serve(app(state_with(MockSearch::new(None), config))).await;
        let me = "198.51.100.61";

        for attempt in 1..=2 {
            assert_eq!(status_as(&format!("{url}{path}"), me).await, reqwest::StatusCode::OK, "{path} 第 {attempt} 次应通过");
        }
        let (status, body, headers) = get_as(&format!("{url}{path}"), me).await;
        assert_eq!(status, reqwest::StatusCode::TOO_MANY_REQUESTS, "{path} 第 3 次应被限流");
        assert_eq!(body["error"]["code"], "rate_limited", "{path}");
        assert_eq!(headers["x-xishu-module"], module, "{path} 应落在 {module} 桶");
        assert!(headers.contains_key(header::RETRY_AFTER));

        // 换一个 IP：自己的桶是满的。
        assert_eq!(status_as(&format!("{url}{path}"), "203.0.113.62").await, reqwest::StatusCode::OK, "{path} 换 IP 不应被拖累");
    }
}

#[tokio::test]
async fn compat_path_shares_new_tool_bucket() {
    let mut config = test_config();
    config.ratelimit.enabled = true;
    config.ratelimit.per_minute = 30;
    for module in ["text", "time", "classroom"] {
        config.ratelimit.per_module.insert(module.to_string(), 2);
    }
    let url = serve(app(state_with(MockSearch::new(None), config))).await;
    let me = "198.51.100.63";
    // 同一 IP 换模块可继续用；换前缀、换同模块的具体接口不能重置额度。
    for (module, first, second) in [
        ("text", "/text/hash?text=abc", "/text/count?text=abc"),
        ("classroom", "/classroom/school-week?start=2026-09-02", "/classroom/groups?size=5&groups=2"),
        ("time", "/time/countdown?target=0&at=1", "/time"),
    ] {
        for path in [format!("{url}/v1{first}"), format!("{url}/api/v1{second}")] {
            let (status, _, headers) = get_as(&path, me).await;
            assert_eq!(status, reqwest::StatusCode::OK, "{path}");
            assert_eq!(headers["x-xishu-module"], module);
            assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        }
        let (status, body, headers) = get_as(&format!("{url}/api/v1{first}"), me).await;
        assert_eq!(status, reqwest::StatusCode::TOO_MANY_REQUESTS, "{module} 的两个前缀应共用桶");
        assert_eq!(body["error"]["code"], "rate_limited");
        assert_eq!(headers["x-xishu-module"], module);
        assert!(headers.contains_key(header::RETRY_AFTER));
    }
}

#[tokio::test]
async fn openapi_tags_cover_every_operation() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;
    let (status, spec, _) = get_json(&format!("{url}/v1/openapi.json")).await;
    assert_eq!(status, reqwest::StatusCode::OK);

    let allowed = ["time", "weather", "quote", "text", "convert", "misc", "network", "almanac", "classroom", "calendar", "poetry", "data"];
    let tags = spec["tags"].as_array().expect("顶层 tags 应是数组");
    assert_eq!(tags.len(), allowed.len(), "落地页按 tags 分组，slug 集合必须固定");
    for tag in tags {
        let name = tag["name"].as_str().unwrap();
        assert!(allowed.contains(&name), "未知 tag：{name}");
        let description = tag["description"].as_str().unwrap_or("");
        assert!(description.chars().any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch)), "tag {name} 需要中文说明");
    }

    let expected = [
        ("/v1/health", "misc"),
        ("/v1/openapi.json", "misc"),
        ("/v1/time", "time"),
        ("/v1/weather", "weather"),
        ("/v1/quote", "quote"),
        ("/v1/quote/categories", "quote"),
        ("/v1/quote/count", "quote"),
        ("/v1/almanac", "almanac"),
        ("/v1/text/base64", "text"),
        ("/v1/text/hash", "text"),
        ("/v1/text/count", "text"),
        ("/v1/convert/json", "convert"),
        ("/v1/convert/units", "convert"),
        ("/v1/time/convert", "time"),
        ("/v1/time/countdown", "time"),
        ("/v1/misc/date-diff", "misc"),
        ("/v1/misc/random", "misc"),
        ("/v1/image/qrcode", "convert"),
        ("/v1/district", "misc"),
        ("/v1/pinyin", "text"),
        ("/v1/color", "convert"),
        ("/v1/classroom/school-week", "classroom"),
        ("/v1/classroom/groups", "classroom"),
        ("/v1/calendar/month", "calendar"),
        ("/v1/calendar/workdays", "calendar"),
        ("/v1/calendar/offset", "calendar"),
        ("/v1/calendar/solar-terms", "calendar"),
        ("/v1/calendar/progress", "calendar"),
        ("/v1/time/world-clock", "time"),
        ("/v1/time/zones", "time"),
        ("/v1/poetry/daily", "poetry"),
        ("/v1/poetry/search", "poetry"),
        ("/v1/convert/radix", "convert"),
        ("/v1/convert/aspect-ratio", "convert"),
        ("/v1/convert/paper", "convert"),
        ("/v1/text/url-codec", "text"),
        ("/v1/color/contrast", "convert"),
        ("/v1/data/statistics", "data"),
    ];
    for (path, tag) in expected {
        let operation = &spec["paths"][path]["get"];
        assert_eq!(operation["tags"][0], tag, "{path} 的 tag");
        assert!(operation["operationId"].is_string(), "{path} 缺少 operationId");
        // 健康状态与规范文档只用主路径，业务接口都要有同 handler 的兼容路径。
        if matches!(path, "/v1/health" | "/v1/openapi.json") {
            continue;
        }
        let alias = path.replacen("/v1", "/api/v1", 1);
        let alias_operation = &spec["paths"][alias.as_str()]["get"];
        assert_eq!(alias_operation["summary"], operation["summary"], "{alias} 的中文标题应与 {path} 一致");
        assert_eq!(alias_operation["tags"], operation["tags"], "{alias} 的 tag 应与 {path} 一致");
        assert_eq!(alias_operation["parameters"], operation["parameters"], "{alias} 的参数应与 {path} 一致");
        let description = alias_operation["description"].as_str().unwrap_or("");
        assert!(description.starts_with(&format!("与 {path} 等价")), "{alias} 应说明与 {path} 等价：{description}");
    }

    // operationId 会成为 SDK 的方法名；主路径和别名也要能分别生成。
    let mut operation_ids = std::collections::HashSet::new();
    // 中文可读性：只看 openapi.json 就能拼出接口页（标题 + 说明 + 参数表 + 字段表）。
    let cjk = |text: &str| text.chars().any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch));
    for (path, item) in spec["paths"].as_object().unwrap() {
        let operation = &item["get"];
        let id = operation["operationId"].as_str().filter(|id| !id.is_empty()).expect("缺少 operationId");
        assert!(operation_ids.insert(id), "{path} 的 operationId {id} 重复");
        let summary = operation["summary"].as_str().unwrap_or("");
        assert!(cjk(summary), "{path} 的 summary 必须是中文短标题：{summary}");
        assert!(!summary.contains("/v1") && !summary.contains("GET"), "{path} 的 summary 不应只是路径：{summary}");
        assert!(cjk(operation["description"].as_str().unwrap_or("")), "{path} 缺少中文 description");
        if let Some(parameters) = operation["parameters"].as_array() {
            for parameter in parameters {
                assert!(
                    cjk(parameter["description"].as_str().unwrap_or("")),
                    "{path} 的参数 {} 缺少中文说明",
                    parameter["name"]
                );
            }
        }
    }
    for (name, schema) in spec["components"]["schemas"].as_object().unwrap() {
        for (field, property) in schema["properties"].as_object().unwrap() {
            assert!(cjk(property["description"].as_str().unwrap_or("")), "{name}.{field} 缺少中文说明");
        }
    }

    // 每个 operation 都必须带 tags，且都在允许集合内。
    for (path, item) in spec["paths"].as_object().unwrap() {
        if item.get("$ref").is_some() {
            continue;
        }
        let operation = &item["get"];
        let tags = operation["tags"].as_array().unwrap_or_else(|| panic!("{path} 缺少 tags"));
        assert!(!tags.is_empty(), "{path} tags 不能为空");
        for tag in tags {
            assert!(allowed.contains(&tag.as_str().unwrap()), "{path} 用了未知 tag {tag}");
        }
    }
}

// ---------------------------------------------------------------- 农历与第二批本地工具

/// 农历：日期/干支/生肖/节气/宜忌都必须来自 lunar-rs 的真实算法，且 /api/v1 完全等价。
#[tokio::test]
async fn almanac_serves_lunar_fields_and_rejects_bad_input() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;

    let body = assert_compat(&url, "/almanac?date=2026-10-30").await;
    assert_eq!(body["date"], "2026-10-30");
    assert_eq!(body["lunar"]["year"], "丙午");
    assert_eq!(body["lunar"]["month"], "九月");
    assert_eq!(body["lunar"]["day"], "廿一");
    assert_eq!(body["lunar"]["text"], "丙午年九月廿一");
    assert_eq!(body["zodiac"], "马");
    assert_eq!(body["ganzhi"]["year"], "丙午");
    assert_eq!(body["ganzhi"]["month"], "戊戌");
    assert_eq!(body["ganzhi"]["day"], "丁丑");
    assert_eq!(body["solar_term"], "霜降");
    assert_eq!(body["jieqi_today"], false);
    assert_eq!(body["weekday_zh"], "星期五");
    assert_eq!(body["timezone"], "Asia/Shanghai");
    assert_eq!(body["source"], "lunar-rs");
    assert!(!body["yi"].as_array().unwrap().is_empty(), "宜必须算出来");
    assert!(!body["ji"].as_array().unwrap().is_empty(), "忌必须算出来");

    // 节气当天：jieqi_today 才是 true。
    let (status, body, headers) = get_json(&format!("{url}/v1/almanac?date=2026-10-23")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "public, max-age=3600");
    assert_eq!(body["solar_term"], "霜降");
    assert_eq!(body["jieqi_today"], true);

    // 闰月要写成「闰六月」，不能出现「闰六月月」。
    let (_, leap, _) = get_json(&format!("{url}/v1/almanac?date=2025-08-01")).await;
    assert_eq!(leap["lunar"]["month"], "闰六月");
    assert_eq!(leap["lunar"]["text"], "乙巳年闰六月初八");

    // 节日：春节那天要出现「春节」。
    let (_, spring, _) = get_json(&format!("{url}/v1/almanac?date=2026-02-17")).await;
    assert!(spring["festivals"].as_array().unwrap().iter().any(|name| name == "春节"));

    // 非法输入一律 400，且错误体保持统一形状。
    for query in ["?date=2026-02-30", "?date=1899-12-31", "?date=2026-1-1", "?date=2101-01-01", "?tz=Mars/Base", "?date=abc"] {
        let (status, body, headers) = get_json(&format!("{url}/v1/almanac{query}")).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "query {query:?}");
        assert_eq!(body["error"]["code"], "bad_request", "query {query:?}");
        assert_eq!(headers["x-xishu-module"], "almanac");
    }
}

#[tokio::test]
async fn pinyin_covers_three_styles_and_rejects_bad_style() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;

    let full = assert_compat(&url, &format!("/pinyin?{}", q(&[("text", "南岸区")]))).await;
    assert_eq!(full["pinyin"], "nan an qu");
    assert_eq!(full["style"], "full");
    assert_eq!(full["syllables"], serde_json::json!(["nan", "an", "qu"]));

    let initials = assert_compat(&url, &format!("/pinyin?{}", q(&[("text", "南岸区"), ("style", "initials")]))).await;
    assert_eq!(initials["pinyin"], "naq");

    let tone = assert_compat(&url, &format!("/pinyin?{}", q(&[("text", "南岸区"), ("style", "tone")]))).await;
    assert_eq!(tone["pinyin"], "nán àn qū");

    // 非汉字原样保留，原文空格不重复补。
    let mixed = assert_compat(&url, &format!("/pinyin?{}", q(&[("text", "Hello 南岸区 2026")]))).await;
    assert_eq!(mixed["pinyin"], "Hello nan an qu 2026");

    let (status, body, _) = get_json(&format!("{url}/v1/pinyin?{}", q(&[("text", "hi"), ("style", "abc")]))).await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "bad_request");
    let (status, body, _) = get_json(&format!("{url}/v1/pinyin")).await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST);
    assert!(body["error"]["message"].as_str().unwrap().contains("text"));
}

#[tokio::test]
async fn text_count_reports_hanzi_letters_and_reading_time() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;

    let body = assert_compat(&url, &format!("/text/count?{}", q(&[("text", "南岸区 hello 2026")]))).await;
    assert_eq!(body["chars"], 14);
    assert_eq!(body["chars_no_space"], 12);
    assert_eq!(body["hanzi"], 3);
    assert_eq!(body["letters"], 5);
    assert_eq!(body["digits"], 4);
    assert_eq!(body["words"], 5, "3 个汉字 + hello + 2026");
    assert!(body["reading_seconds"].as_u64().unwrap() >= 1);
    assert!(body["reading_minutes"].as_f64().unwrap() > 0.0);

    // 空文本不报错，全部归零。
    let (status, empty, _) = get_json(&format!("{url}/v1/text/count?text=")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(empty["chars"], 0);
    assert_eq!(empty["reading_seconds"], 0);

    let (status, body, _) = get_json(&format!("{url}/v1/text/count")).await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST);
    assert!(body["error"]["message"].as_str().unwrap().contains("text"));
}

#[tokio::test]
async fn units_converts_across_kinds_and_lists_supported_units() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;

    let mile = assert_compat(&url, &format!("/convert/units?{}", q(&[("value", "1"), ("from", "km"), ("to", "mile"), ("kind", "length")]))).await;
    assert_eq!(mile["kind"], "length");
    assert_eq!(mile["from"], "km");
    assert_eq!(mile["from_name"], "公里");
    assert!((mile["result"].as_f64().unwrap() - 0.621_371_192_237).abs() < 1e-9, "{mile}");

    let (_, temp, _) = get_json(&format!("{url}/v1/convert/units?{}", q(&[("value", "100"), ("from", "c"), ("to", "f"), ("kind", "temperature")]))).await;
    assert_eq!(temp["result"], 212.0);

    let (_, data, _) = get_json(&format!("{url}/v1/convert/units?{}", q(&[("value", "1"), ("from", "gb"), ("to", "mb"), ("kind", "data")]))).await;
    assert_eq!(data["result"], 1024.0);

    let (_, area, _) = get_json(&format!("{url}/v1/convert/units?{}", q(&[("value", "1"), ("from", "亩"), ("to", "m2"), ("kind", "area")]))).await;
    assert!((area["result"].as_f64().unwrap() - 666.666_666_667).abs() < 1e-6);

    // 未知单位：400，并把该 kind 支持的单位列出来。
    let (status, body, _) = get_json(&format!("{url}/v1/convert/units?{}", q(&[("value", "1"), ("from", "parsec"), ("to", "m"), ("kind", "length")]))).await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "bad_request");
    let message = body["error"]["message"].as_str().unwrap();
    let hint = body["error"]["hint"].as_str().unwrap();
    assert!(message.contains("parsec"), "{message}");
    for unit in ["m", "km", "mile", "inch"] {
        assert!(hint.contains(unit), "hint 应列出 {unit}：{hint}");
    }

    // 未知 kind / 非数字 value 也是 400。
    let (status, body, _) = get_json(&format!("{url}/v1/convert/units?{}", q(&[("value", "1"), ("from", "m"), ("to", "km"), ("kind", "volume2")]))).await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST);
    assert!(body["error"]["hint"].as_str().unwrap().contains("temperature"));
    let (status, _, _) = get_json(&format!("{url}/v1/convert/units?{}", q(&[("value", "abc"), ("from", "m"), ("to", "km")]))).await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn color_converts_between_formats_and_rejects_garbage() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;

    let body = assert_compat(&url, "/color?value=%23ff6ad9&to=hex").await;
    assert_eq!(body["hex"], "#ff6ad9");
    assert_eq!(body["rgb"], serde_json::json!({"r": 255, "g": 106, "b": 217}));
    assert_eq!(body["text"], "#ff6ad9");
    assert_eq!(body["is_dark"], false);
    assert!(body["luminance"].as_f64().unwrap() > 0.2 && body["luminance"].as_f64().unwrap() < 0.6);
    assert_eq!(body["hsl"]["h"], 315.3);

    // 三种输入写法指向同一个颜色，to 切换主输出。
    for input in ["rgb(255,106,217)", "hsl(315.3,100%,70.8%)"] {
        let (status, same, _) = get_json(&format!("{url}/v1/color?{}", q(&[("value", input), ("to", "hsv")]))).await;
        assert_eq!(status, reqwest::StatusCode::OK, "输入 {input}");
        assert_eq!(same["hex"], "#ff6ad9", "输入 {input}");
        assert!(same["text"].as_str().unwrap().starts_with("hsv("), "输入 {input}");
    }

    // 中英文色名都认，返回规范英文名。
    let (_, red, _) = get_json(&format!("{url}/v1/color?{}", q(&[("value", "红"), ("to", "rgb")]))).await;
    assert_eq!(red["hex"], "#ff0000");
    assert_eq!(red["name"], "red");
    assert_eq!(red["text"], "rgb(255, 0, 0)");
    assert_eq!(red["is_dark"], true, "纯红按感知亮度算深色");

    for (query, expected) in [
        ("?value=nope", "颜色"),
        ("?value=%2312", "hex"),
        ("?value=rgb(300,0,0)", "颜色"),
        ("?value=%23ff6ad9&to=cmyk", "to"),
        ("", "value"),
    ] {
        let (status, body, _) = get_json(&format!("{url}/v1/color{query}")).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "query {query:?}");
        assert_eq!(body["error"]["code"], "bad_request", "query {query:?}");
        assert!(
            body["error"]["message"].as_str().unwrap().contains(expected),
            "query {query:?} 的报错应提到 {expected}：{body}"
        );
    }
}

// ---------------------------------------------------------------- 时钟和课堂接口

#[tokio::test]
async fn calendar_and_layout_examples_work_on_both_prefixes() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;
    for (path, module) in [
        ("/calendar/month?month=2024-02", "calendar"),
        ("/calendar/workdays?from=2024-02-28&to=2024-03-04", "calendar"),
        ("/calendar/offset?date=2024-03-01&amount=1&unit=weekdays", "calendar"),
        ("/calendar/solar-terms?year=2024", "calendar"),
        ("/calendar/progress?date=2024-02-29", "calendar"),
        ("/convert/radix?value=9007199254740993&from=10&to=16", "convert"),
        ("/convert/aspect-ratio?width=1920&height=1080&target_width=1280", "convert"),
        ("/convert/paper?size=A4&orientation=portrait&dpi=300", "convert"),
        ("/text/url-codec?mode=decode&text=%25E6%2598%2594%252B", "text"),
        ("/color/contrast?foreground=%23777777&background=white", "color"),
    ] {
        let (status, body, _) = get_json(&format!("{url}/v1{path}")).await;
        let (alias_status, alias_body, headers) = get_json(&format!("{url}/api/v1{path}")).await;
        assert_eq!((status.as_u16(), alias_status.as_u16()), (200, 200), "{path}: {body}");
        assert_eq!(body, alias_body, "{path}");
        assert_eq!(headers["x-xishu-module"], module);
    }
}

#[tokio::test]
async fn old_config_without_poetry_disables_both_routes_and_keeps_quotes_available() {
    let config: Config = serde_json::from_value(serde_json::json!({
        "modules": {"time": true, "weather": true, "quote": true, "almanac": true},
        "ratelimit": {"enabled": false}
    })).expect("旧配置没有 poetry 字段也应正常启动");
    let url = serve(app(state_with(MockSearch::new(None), config))).await;
    let (status, health, _) = get_json(&format!("{url}/v1/health")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(health["modules"]["poetry"], false);
    assert_eq!(health["modules"]["quote"], true);

    for prefix in ["/v1", "/api/v1"] {
        for path in [
            "/poetry/daily?date=2024-02-29", "/poetry/search?page_size=1",
            "/poetry/daily?date=invalid", "/poetry/search?page_size=0",
        ] {
            let (status, body, headers) = get_json(&format!("{url}{prefix}{path}")).await;
            assert_eq!(status, reqwest::StatusCode::NOT_IMPLEMENTED, "{prefix}{path}");
            assert_eq!(body["error"]["code"], "module_disabled");
            assert_eq!(headers["x-xishu-module"], "poetry");
            assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        }
    }
    let (status, quote, _) = get_json(&format!("{url}/v1/quote")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert!(quote["value"].as_str().is_some_and(|s| !s.trim().is_empty()));
}

#[tokio::test]
async fn poetry_opt_in_serves_daily_and_search_on_both_prefixes() {
    let mut config = test_config();
    config.modules.poetry = true;
    let url = serve(app(state_with(MockSearch::new(None), config))).await;
    let (status, health, _) = get_json(&format!("{url}/v1/health")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(health["modules"]["poetry"], true);

    let daily = assert_compat(&url, "/poetry/daily?date=2024-02-29").await;
    assert_eq!(daily["date"], "2024-02-29");
    assert!(daily["poem"]["title"].as_str().is_some_and(|s| !s.is_empty()));
    let search = assert_compat(&url, "/poetry/search?page_size=1").await;
    assert_eq!(search["results"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn world_clock_shares_one_instant_across_local_dates() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;
    let result = assert_compat(&url, "/time/zones?q=New%20York").await;
    assert_eq!(result["zones"][0], "America/New_York");
    let path = "/time/world-clock?zones=Asia/Shanghai,America/New_York&at=2024-07-01T01:00:00Z";
    let clocks = &assert_compat(&url, path).await["clocks"];
    assert_eq!(clocks[0]["date"], "2024-07-01");
    assert_eq!(clocks[0]["local_time"], "09:00:00");
    assert_eq!(clocks[1]["date"], "2024-06-30");
    assert_eq!(clocks[1]["local_time"], "21:00:00");
    assert_eq!(clocks[1]["utc_offset_seconds"], -14400);
    for path in ["/time/world-clock?zones=UTC,Mars/Base", "/time/world-clock?zones=", "/time/zones?limit=101",
                 "/time/world-clock?zones=Asia/Shanghai&at=253402300799"] {
        assert_eq!(get_json(&format!("{url}/v1{path}")).await.0.as_u16(), 400, "{path}");
    }
}

#[tokio::test]
async fn statistics_summarizes_finite_samples_and_rejects_missing_values() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;
    let values = assert_compat(&url, "/data/statistics?values=2,4,4,4,5,5,7,9").await;
    assert_eq!(values["count"], 8);
    for (key, expected) in [("min", 2.), ("max", 9.), ("sum", 40.), ("mean", 5.), ("median", 4.5), ("population_stddev", 2.)] {
        assert_eq!(values[key].as_f64(), Some(expected), "{key}");
    }
    let single = assert_compat(&url, "/data/statistics?values=-2").await;
    assert_eq!(single["median"].as_f64(), Some(-2.));
    assert_eq!(single["population_stddev"].as_f64(), Some(0.));
    for values in ["", "1,,3", "NaN", "1,1e20"] {
        assert_eq!(get_json(&format!("{url}/v1/data/statistics?values={values}")).await.0.as_u16(), 400);
    }
}

#[tokio::test]
async fn countdown_measures_elapsed_time_across_offset_changes() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;
    // 纽约春季拨快一小时：两个本地午夜之间是 23 小时，另保留 250 毫秒。
    let query = q(&[("at", "2026-03-08T00:00:00.100-05:00"), ("target", "2026-03-09T00:00:00.350-04:00")]);
    let dst = assert_compat(&url, &format!("/time/countdown?{query}")).await;
    assert_eq!(dst["status"], "future");
    assert_eq!(dst["delta_ms"], 82_800_250);
    assert_eq!(dst["target_ms"].as_i64().unwrap() - dst["at_ms"].as_i64().unwrap(), 82_800_250);
    for (key, expected) in [("days", 0), ("hours", 23), ("minutes", 0), ("seconds", 0), ("milliseconds", 250)] {
        assert_eq!(dst[key], expected, "{key}");
    }

    // Unix 秒和带偏移的时间指向同一条时间线。过去时方向在 delta_ms，分量保持非负。
    let past = assert_compat(&url, "/time/countdown?target=0&at=1970-01-02T01:02:03.004Z").await;
    assert_eq!(past, serde_json::json!({
        "at_ms": 90_123_004, "target_ms": 0, "delta_ms": -90_123_004, "status": "past",
        "days": 1, "hours": 1, "minutes": 2, "seconds": 3, "milliseconds": 4
    }));
    let equal = assert_compat(&url, "/time/countdown?at=0&target=1970-01-01T08:00:00%2B08:00").await;
    assert_eq!(equal["status"], "now");
    assert_eq!(equal["delta_ms"], 0);
    assert_eq!(equal["target_ms"], 0);
    let (status, live, headers) = get_json(&format!("{url}/v1/time/countdown?target=0")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert!(live["at_ms"].as_i64().unwrap() > 0);
    assert_eq!(live["delta_ms"].as_i64(), live["at_ms"].as_i64().map(|ms| -ms));
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
}

#[tokio::test]
async fn school_week_changes_on_monday() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;
    // start 是第一周中的星期三；前一周还没开学，本周的周一到周日都属于第一周。
    for (date, week, parity) in [
        ("2026-08-30", None, None),
        ("2026-08-31", Some(1), Some("odd")),
        ("2026-09-06", Some(1), Some("odd")),
        ("2026-09-07", Some(2), Some("even")),
    ] {
        let path = format!("/classroom/school-week?start=2026-09-02&date={date}&tz=Asia/Shanghai");
        let body = assert_compat(&url, &path).await;
        assert_eq!(body["start"], "2026-09-02");
        assert_eq!(body["date"], date);
        assert_eq!(body["timezone"], "Asia/Shanghai");
        assert_eq!(body["week"], serde_json::json!(week), "{date}");
        assert_eq!(body["parity"], serde_json::json!(parity), "{date}");
    }
}

#[tokio::test]
async fn classroom_groups_balance_each_seat_once_on_both_paths() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;
    for prefix in ["/v1", "/api/v1"] {
        // 随机顺序不能按字节比对；每个座号恰好出现一次，分组人数差至多一人。
        let (status, body, headers) = get_json(&format!("{url}{prefix}/classroom/groups?size=11&groups=4")).await;
        assert_eq!(status, reqwest::StatusCode::OK);
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(body["size"], 11);
        assert_eq!(body["group_count"], 4);
        let groups = body["groups"].as_array().unwrap();
        let mut sizes = Vec::new();
        let mut seats = Vec::new();
        for group in groups {
            let members = group.as_array().unwrap();
            sizes.push(members.len());
            seats.extend(members.iter().map(|seat| seat.as_u64().unwrap()));
        }
        sizes.sort_unstable();
        seats.sort_unstable();
        assert_eq!(sizes, [2, 3, 3, 3]);
        assert_eq!(seats, (1..=11).collect::<Vec<_>>());
    }
}

#[tokio::test]
async fn classroom_and_countdown_invalid_queries_use_the_api_error_envelope() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;
    for (path, module) in [
        ("/v1/classroom/school-week?start=2026-9-2", "classroom"),
        ("/api/v1/classroom/school-week?start=2026-09-02&tz=Mars/Base", "classroom"),
        ("/v1/classroom/groups?size=5&groups=6", "classroom"),
        ("/api/v1/classroom/groups?size=201&groups=2", "classroom"),
        ("/v1/time/countdown?at=0", "time"),
        ("/api/v1/time/countdown?target=2026-03-08T02:30:00", "time"),
        ("/v1/time/countdown?target=0&at=invalid", "time"),
    ] {
        let (status, body, headers) = get_json(&format!("{url}{path}")).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(body["error"]["code"], "bad_request", "{path}");
        assert!(!body["error"]["hint"].as_str().unwrap().is_empty(), "{path}");
        assert_eq!(headers["x-xishu-module"], module, "{path}");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store", "{path}");
    }
}

// ---------------------------------------------------------------- CORS

/// 公开只读 API：任何来源都必须能直接调用，且**只能有一个** ACAO 头（重复头会让浏览器报错）。
#[tokio::test]
async fn cors_is_open_to_every_origin_including_errors_and_static() {
    let dir = temp_base();
    write_site(dir.path());
    let url = serve(app(state_at(dir.path()))).await;

    let cases = [
        ("/v1/health", reqwest::StatusCode::OK),
        ("/v1/almanac", reqwest::StatusCode::OK),
        ("/v1/does-not-exist", reqwest::StatusCode::NOT_FOUND),
        ("/assets/app-3f9c1a.js", reqwest::StatusCode::OK),
        ("/", reqwest::StatusCode::OK),
    ];
    for (path, expected) in cases {
        let response = client()
            .get(format!("{url}{path}"))
            .header(header::ORIGIN, "https://example.com")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{path}");
        let values: Vec<_> = response
            .headers()
            .get_all(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .iter()
            .collect();
        assert_eq!(values.len(), 1, "{path} 必须只有一个 Access-Control-Allow-Origin，实际 {values:?}");
        assert_eq!(values[0], "*", "{path} 的 ACAO");
        // `*` 与凭据不能共存：加了 Allow-Credentials 浏览器会整体拒绝。
        assert!(
            response.headers().get(header::ACCESS_CONTROL_ALLOW_CREDENTIALS).is_none(),
            "{path} 不应带 Access-Control-Allow-Credentials"
        );
        // 允许的头与方法也要给全，浏览器才会真的放行自定义请求头。
        assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_METHODS], "GET, HEAD, OPTIONS");
        assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_HEADERS], "*");
        let exposed = response.headers()[header::ACCESS_CONTROL_EXPOSE_HEADERS].to_str().unwrap();
        for name in ["x-xishu-module", "retry-after"] {
            assert!(exposed.split(',').any(|h| h.trim().eq_ignore_ascii_case(name)), "{path} 应允许浏览器读取 {name}");
        }
    }
}

/// 预检直接 204、带 CORS 头，且**不跑业务、不计入限流**；未知路径也一样。
#[tokio::test]
async fn preflight_returns_204_without_touching_rate_limit() {
    let mut config = test_config();
    config.ratelimit.enabled = true;
    config.ratelimit.per_minute = 1;
    config.ratelimit.per_module.insert("health".to_string(), 0);
    let url = serve(app(state_with(MockSearch::new(None), config))).await;
    let me = "198.51.100.90";

    for path in ["/v1/time", "/v1/quote?count=1", "/v1/does-not-exist"] {
        for _ in 0..5 {
            let response = client()
                .request(reqwest::Method::OPTIONS, format!("{url}{path}"))
                .header("x-forwarded-for", me)
                .header(header::ORIGIN, "https://example.com")
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), reqwest::StatusCode::NO_CONTENT, "预检 {path} 应 204");
            assert_eq!(response.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*", "{path}");
            assert_eq!(response.headers()[header::ACCESS_CONTROL_MAX_AGE], "86400", "{path}");
            assert!(response.bytes().await.unwrap().is_empty(), "预检不应有正文：{path}");
        }
    }

    // 预检没吃掉额度：额度 1 的 time 仍能正常 GET 一次，第二次才 429。
    assert_eq!(
        get_as(&format!("{url}/v1/time"), me).await.0,
        reqwest::StatusCode::OK,
        "预检不应计入限流"
    );
    assert_eq!(get_as(&format!("{url}/v1/time"), me).await.0, reqwest::StatusCode::TOO_MANY_REQUESTS);
}
