use std::{net::SocketAddr, sync::Arc};

use axum::{extract::{ConnectInfo, Request, State}, http::{header, HeaderValue, Method, StatusCode},
    middleware::{self, Next}, response::{IntoResponse, Response}, routing::get, Router};

use crate::{error::ApiError, state::AppState, web};

pub mod almanac;
pub mod color;
pub mod convert;
pub mod district;
pub mod health;
pub mod image;
pub mod misc;
pub mod pinyin;
pub mod quote;
pub mod text;
pub mod time;
pub mod time_convert;
pub mod weather;

pub fn app(state: Arc<AppState>) -> Router {
    let api = Router::new()
        .route("/v1/health", get(health::get))
        .route("/v1/time", get(time::get))
        .route("/v1/weather", get(weather::get))
        .route("/v1/quote", get(quote::get))
        .route("/v1/quote/categories", get(quote::categories))
        .route("/v1/quote/count", get(quote::count))
        .route("/v1/almanac", get(almanac::get))
        .route("/v1/openapi.json", get(openapi))
        // 第一批本地工具：纯计算，无上游。
        .route("/v1/text/base64", get(text::base64))
        .route("/v1/text/hash", get(text::hash))
        .route("/v1/text/count", get(text::count))
        .route("/v1/convert/json", get(convert::json))
        .route("/v1/convert/units", get(convert::units))
        .route("/v1/time/convert", get(time_convert::convert))
        .route("/v1/misc/date-diff", get(misc::date_diff))
        .route("/v1/misc/random", get(misc::random))
        .route("/v1/image/qrcode", get(image::qrcode))
        .route("/v1/district", get(district::get))
        .route("/v1/pinyin", get(pinyin::get))
        .route("/v1/color", get(color::get))
        // 挂相同 handler，而非重定向；查询参数和响应逻辑完全共用。
        .route("/api/v1/time", get(time::get))
        .route("/api/v1/weather", get(weather::get))
        .route("/api/v1/quote", get(quote::get))
        .route("/api/v1/quote/categories", get(quote::categories))
        .route("/api/v1/quote/count", get(quote::count))
        .route("/api/v1/almanac", get(almanac::get))
        .route("/api/v1/text/base64", get(text::base64))
        .route("/api/v1/text/hash", get(text::hash))
        .route("/api/v1/text/count", get(text::count))
        .route("/api/v1/convert/json", get(convert::json))
        .route("/api/v1/convert/units", get(convert::units))
        .route("/api/v1/time/convert", get(time_convert::convert))
        .route("/api/v1/misc/date-diff", get(misc::date_diff))
        .route("/api/v1/misc/random", get(misc::random))
        .route("/api/v1/image/qrcode", get(image::qrcode))
        .route("/api/v1/district", get(district::get))
        .route("/api/v1/pinyin", get(pinyin::get))
        .route("/api/v1/color", get(color::get))
        // /v1 与 /api/v1 下的未知路径仍然只给统一 JSON 错误体，不落到落地页。
        .route("/v1/{*rest}", get(not_found))
        .route("/api/v1/{*rest}", get(not_found))
        .method_not_allowed_fallback(method_not_allowed)
        .layer(middleware::from_fn_with_state(state.clone(), common))
        .with_state(state.clone());
    // 其余路径交给静态落地页；www/ 缺失时它自己回 JSON 404，API 完全不受影响。
    let app = api.fallback_service(web::router(state.web_root.clone()));
    // CORS 与预检是**全局唯一来源**：包在路由最外层，API、落地页、静态资源、错误体全都经过它，
    // nginx 不再写任何 Access-Control-* 头（两处都写会让浏览器看到重复头直接报错）。
    app.layer(middleware::from_fn(cors))
}

/// 公开只读接口：`Access-Control-Allow-Origin: *` 是唯一正确的策略。
///
/// 服务无账号、无 cookie、不区分调用方，所以不设 `Access-Control-Allow-Credentials`
/// （`*` 与凭据不能共存，加了反而让浏览器整体拒绝）。
async fn cors(request: Request, next: Next) -> Response {
    // 预检不跑业务、不计入限流：直接 204，只带 CORS 头。
    if request.method() == Method::OPTIONS {
        let mut response = StatusCode::NO_CONTENT.into_response();
        response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        allow_cors(response.headers_mut());
        return response;
    }
    let mut response = next.run(request).await;
    allow_cors(response.headers_mut());
    response
}

fn allow_cors(headers: &mut axum::http::HeaderMap) {
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, HEAD, OPTIONS"));
    headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("*"));
    headers.insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("86400"));
}

async fn openapi() -> &'static str {
    include_str!("../../assets/openapi.json")
}

async fn not_found() -> ApiError {
    ApiError::NotFound("接口不存在", "请查看 /v1/openapi.json")
}

async fn method_not_allowed() -> Response {
    let mut response = ApiError::BadRequest("仅支持 GET 请求", "请用 GET 调用接口").into_response();
    *response.status_mut() = StatusCode::METHOD_NOT_ALLOWED;
    response
}

fn module_for(path: &str) -> &'static str {
    match path {
        "/v1/health" => "health",
        "/v1/time" | "/api/v1/time" => "time",
        "/v1/weather" | "/api/v1/weather" => "weather",
        "/v1/quote" | "/api/v1/quote"
        | "/v1/quote/categories" | "/api/v1/quote/categories"
        | "/v1/quote/count" | "/api/v1/quote/count" => "quote",
        "/v1/almanac" | "/api/v1/almanac" => "almanac",
        "/v1/openapi.json" => "openapi",
        // 本地工具按工具类别分桶；/api/v1 兼容路径与 /v1 共用同一个桶。
        "/v1/text/base64" | "/api/v1/text/base64" | "/v1/text/hash" | "/api/v1/text/hash"
        | "/v1/text/count" | "/api/v1/text/count" => "text",
        "/v1/convert/json" | "/api/v1/convert/json" | "/v1/convert/units" | "/api/v1/convert/units" => "convert",
        "/v1/pinyin" | "/api/v1/pinyin" => "pinyin",
        "/v1/color" | "/api/v1/color" => "color",
        "/v1/time/convert" | "/api/v1/time/convert" => "time",
        "/v1/misc/date-diff" | "/api/v1/misc/date-diff" | "/v1/misc/random" | "/api/v1/misc/random" => "misc",
        "/v1/image/qrcode" | "/api/v1/image/qrcode" => "image",
        "/v1/district" | "/api/v1/district" => "district",
        _ => "unknown",
    }
}

async fn common(State(state): State<Arc<AppState>>, mut request: Request, next: Next) -> Response {
    let module = module_for(request.uri().path());
    // 经 nginx 反代时直连对端恒为 127.0.0.1，必须取真实客户端 IP 才能按 IP 分桶。
    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>().map(|address| address.0);
    let ip = crate::client_ip::resolve(peer, request.headers());
    // 同一个解析结果留给 handler（quote 的逐日 uuid 要按 IP 计算），避免两处口径不一致。
    request.extensions_mut().insert(crate::client_ip::ClientIp(ip));
    let limited = state.ratelimit.check(ip, module);
    let mut response = match limited {
        Ok(()) => next.run(request).await,
        Err(error) => error.into_response(),
    };
    let success = response.status().is_success();
    let headers = response.headers_mut();
    // 只有 JSON（或没设类型）的响应才补 charset；二维码等自带 image/svg+xml 不被改写。
    let is_json = headers.get(header::CONTENT_TYPE)
        .is_none_or(|value| value == "application/json");
    if is_json {
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
    }
    headers.insert("X-Xishu-Module", HeaderValue::from_static(module));
    if !success || !headers.contains_key(header::CACHE_CONTROL) {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

pub fn enabled(state: &AppState, module: &str) -> Result<(), ApiError> {
    let enabled = match module {
        "time" => state.config.modules.time,
        "weather" => state.config.modules.weather,
        "quote" => state.config.modules.quote,
        "almanac" => state.config.modules.almanac,
        _ => false,
    };
    if enabled { Ok(()) } else { Err(ApiError::ModuleDisabled) }
}

/// 自行解析 query，避免 axum Query 对重复 category 的反序列化限制和非 JSON 拒绝体。
pub struct Params(Vec<(String, String)>);

impl Params {
    pub fn new(raw: Option<&str>) -> Self {
        Self(url::form_urlencoded::parse(raw.unwrap_or("").as_bytes()).into_owned().collect())
    }

    pub fn one(&self, key: &str) -> Result<Option<&str>, ApiError> {
        let mut values = self.0.iter().filter(|(name, _)| name == key).map(|(_, value)| value.as_str());
        let value = values.next();
        if values.next().is_some() {
            return Err(ApiError::BadRequest("参数重复", "只有 category 允许重复传入"));
        }
        Ok(value)
    }

    pub fn number(&self, key: &str, default: usize, min: usize, max: usize, hint: &'static str) -> Result<usize, ApiError> {
        let Some(value) = self.one(key)? else { return Ok(default); };
        value.parse::<usize>().ok().filter(|value| (min..=max).contains(value))
            .ok_or(ApiError::BadRequest("参数数值越界或格式错误", hint))
    }

    pub fn flag(&self, key: &str) -> Result<bool, ApiError> {
        match self.one(key)? {
            None | Some("0") => Ok(false),
            Some("1") => Ok(true),
            _ => Err(ApiError::BadRequest("开关参数格式错误", "raw / daily 仅支持 0 或 1")),
        }
    }

    pub fn categories(&self) -> Vec<String> {
        let mut categories: Vec<_> = self.0.iter().filter(|(name, _)| name == "category")
            .flat_map(|(_, value)| value.split(','))
            .map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned).collect();
        categories.sort();
        categories.dedup();
        categories
    }
}

/// 文本类参数统一上限：按 UTF-8 字节数算，避免多字节字符把体积算少。
pub fn check_bytes(value: &str, max: usize, hint: &'static str) -> Result<(), ApiError> {
    if value.len() > max {
        Err(ApiError::BadRequest("参数过长", hint))
    } else {
        Ok(())
    }
}
