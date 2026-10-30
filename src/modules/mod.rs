use std::{net::{IpAddr, Ipv4Addr, SocketAddr}, sync::Arc};

use axum::{extract::{ConnectInfo, Request, State}, http::{header, HeaderValue, StatusCode},
    middleware::{self, Next}, response::{IntoResponse, Response}, routing::get, Router};

use crate::{error::ApiError, state::AppState, web};

pub mod health;
pub mod quote;
pub mod time;
pub mod weather;

pub fn app(state: Arc<AppState>) -> Router {
    let api = Router::new()
        .route("/v1/health", get(health::get))
        .route("/v1/time", get(time::get))
        .route("/v1/weather", get(weather::get))
        .route("/v1/quote", get(quote::get))
        .route("/v1/almanac", get(almanac))
        .route("/v1/openapi.json", get(openapi))
        // 挂相同 handler，而非重定向；查询参数和响应逻辑完全共用。
        .route("/api/v1/time", get(time::get))
        .route("/api/v1/weather", get(weather::get))
        .route("/api/v1/quote", get(quote::get))
        // /v1 与 /api/v1 下的未知路径仍然只给统一 JSON 错误体，不落到落地页。
        .route("/v1/{*rest}", get(not_found))
        .route("/api/v1/{*rest}", get(not_found))
        .method_not_allowed_fallback(method_not_allowed)
        .layer(middleware::from_fn_with_state(state.clone(), common))
        .with_state(state.clone());
    // 其余路径交给静态落地页；www/ 缺失时它自己回 JSON 404，API 完全不受影响。
    api.fallback_service(web::router(state.web_root.clone()))
}

async fn almanac() -> ApiError { ApiError::ModuleDisabled }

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
        "/v1/quote" | "/api/v1/quote" => "quote",
        "/v1/almanac" => "almanac",
        "/v1/openapi.json" => "openapi",
        _ => "unknown",
    }
}

async fn common(State(state): State<Arc<AppState>>, request: Request, next: Next) -> Response {
    let module = module_for(request.uri().path());
    let ip = request.extensions().get::<ConnectInfo<SocketAddr>>()
        .map(|address| address.0.ip()).unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    let limited = if module == "health" { Ok(()) } else { state.ratelimit.check(ip) };
    let mut response = match limited {
        Ok(()) => next.run(request).await,
        Err(error) => error.into_response(),
    };
    let success = response.status().is_success();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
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
