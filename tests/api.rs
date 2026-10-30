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
    AppState::load_with_search(&base(), config, search).expect("测试用 AppState 应能加载")
}

/// 监听随机端口并把 app 挂上去，返回 base URL。
async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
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
    reqwest::Client::builder().timeout(std::time::Duration::from_secs(10)).build().unwrap()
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
async fn health_does_not_consume_rate_limit() {
    let mut config = test_config();
    config.ratelimit.enabled = true;
    config.ratelimit.per_minute = 2;
    let url = serve(app(state_with(MockSearch::new(None), config))).await;

    for _ in 0..10 {
        let (status, body, _) = get_json(&format!("{url}/v1/health")).await;
        assert_eq!(status, reqwest::StatusCode::OK);
        assert_eq!(body["name_en"], "CyreneAPI");
    }
    // health 没吃掉额度：time 仍可用满 2 次。
    assert_eq!(get_json(&format!("{url}/v1/time")).await.0, reqwest::StatusCode::OK);
    assert_eq!(get_json(&format!("{url}/v1/time")).await.0, reqwest::StatusCode::OK);
    assert_eq!(get_json(&format!("{url}/v1/time")).await.0, reqwest::StatusCode::TOO_MANY_REQUESTS);
}

// ---------------------------------------------------------------- 静态落地页

/// 临时 base 目录：拷真的 `data/`（地名 + 语录），`www/` 由各用例自己造，
/// 这样落地页用例完全不依赖仓库里真实的 `www/`。
fn temp_base() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("创建临时目录");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    for file in ["places.jsonc", "quotes.jsonc"] {
        std::fs::copy(base().join("data").join(file), data.join(file))
            .unwrap_or_else(|e| panic!("拷贝 data/{file} 失败：{e}"));
    }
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

        // 优先级：/v1 下不存在的路径仍是 API 的 JSON 404，不会被 index.html 顶掉。
        let (status, body, headers) = get_json(&format!("{url}/v1/does-not-exist")).await;
        assert_eq!(status, reqwest::StatusCode::NOT_FOUND);
        assert_eq!(body["error"]["code"], "not_found");
        assert_eq!(headers["x-xishu-module"], "unknown");
    }
}

// ---------------------------------------------------------------- (e) 兼容路径

#[tokio::test]
async fn compat_quote_path_matches_v1() {
    let url = serve(app(state_with(MockSearch::new(None), test_config()))).await;

    // daily=1 同一天同一分类确定性出句，可直接比对正文。
    let (status_v1, v1, _) = get_json(&format!("{url}/v1/quote?count=1&daily=1&category=励志")).await;
    let (status_compat, compat, headers) = get_json(&format!("{url}/api/v1/quote?count=1&daily=1&category=励志")).await;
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
    let (status, repeated, _) = get_json(&format!("{url}/v1/quote?category=励志&category=温柔&count=1&daily=1")).await;
    let (status2, comma, _) = get_json(&format!("{url}/v1/quote?category=励志,温柔&count=1&daily=1")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(status2, reqwest::StatusCode::OK);
    assert_eq!(repeated, comma);

    // 不存在的分类 → 404 not_found。
    let (status, body, _) = get_json(&format!("{url}/v1/quote?category=不存在")).await;
    assert_eq!(status, reqwest::StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "not_found");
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

    // almanac 恒 501。
    let (status, body, headers) = get_json(&format!("{url}/v1/almanac")).await;
    assert_eq!(status, reqwest::StatusCode::NOT_IMPLEMENTED);
    assert_eq!(body["error"]["code"], "module_disabled");
    assert_eq!(headers["x-xishu-module"], "almanac");

    // health 的模块状态。
    let (status, health, _) = get_json(&format!("{url}/v1/health")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(health["modules"]["time"], true);
    assert_eq!(health["modules"]["weather"], true);
    assert_eq!(health["modules"]["quote"], true);
    assert_eq!(health["modules"]["almanac"], false);
    assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));

    // openapi 静态文档可用且是 3.1。
    let (status, spec, _) = get_json(&format!("{url}/v1/openapi.json")).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(spec["openapi"], "3.1.0");
    for path in ["/v1/health", "/v1/time", "/v1/weather", "/v1/quote", "/v1/almanac", "/api/v1/quote"] {
        assert!(spec["paths"].get(path).is_some(), "OpenAPI 缺少 {path}");
    }
}
