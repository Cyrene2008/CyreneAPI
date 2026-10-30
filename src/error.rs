use std::path::PathBuf;

use axum::{http::{header, HeaderValue, StatusCode}, response::{IntoResponse, Response}, Json};
use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StartupError {
    #[error("配置错误：{0}")]
    Config(String),
    #[error("数据加载失败 {path}：{message}")]
    Data { path: PathBuf, message: String },
    #[error("HTTP 客户端初始化失败：{0}")]
    Client(#[from] reqwest::Error),
}

#[derive(Debug, Error)]
pub enum ApiError {
    #[error("{0}")]
    BadRequest(&'static str, &'static str),
    /// 需要拼进动态内容（如 JSON 的行列号）时用它；仍是 400 bad_request。
    #[error("{0}")]
    Invalid(String, &'static str),
    #[error("{0}")]
    NotFound(&'static str, &'static str),
    #[error("请求太频繁")]
    RateLimited { retry_after: u64 },
    #[error("{0}")]
    Upstream(&'static str),
    #[error("模块未启用")]
    ModuleDisabled,
    #[error("内部错误")]
    Internal,
}

#[derive(Serialize)]
struct Envelope {
    error: ErrorBody,
}

#[derive(Serialize)]
struct ErrorBody {
    code: &'static str,
    message: String,
    hint: &'static str,
}

impl ApiError {
    pub fn status(&self) -> StatusCode {
        match self {
            Self::BadRequest(..) | Self::Invalid(..) => StatusCode::BAD_REQUEST,
            Self::NotFound(..) => StatusCode::NOT_FOUND,
            Self::RateLimited { .. } => StatusCode::TOO_MANY_REQUESTS,
            Self::Upstream(..) => StatusCode::BAD_GATEWAY,
            Self::ModuleDisabled => StatusCode::NOT_IMPLEMENTED,
            Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::BadRequest(..) | Self::Invalid(..) => "bad_request",
            Self::NotFound(..) => "not_found",
            Self::RateLimited { .. } => "rate_limited",
            Self::Upstream(..) => "upstream_error",
            Self::ModuleDisabled => "module_disabled",
            Self::Internal => "internal",
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (message, hint) = match &self {
            Self::BadRequest(message, hint) | Self::NotFound(message, hint) => (*message, *hint),
            Self::Invalid(message, hint) => (message.as_str(), *hint),
            Self::RateLimited { .. } => ("超出请求限制", "请 1 分钟后再试"),
            Self::Upstream(message) => (*message, "天气上游暂时不可用，请稍后重试"),
            Self::ModuleDisabled => ("模块未启用", "请查看 /v1/health 的 modules 开关，或联系维护者打开"),
            Self::Internal => ("内部错误", "请稍后重试"),
        };
        let body = Envelope { error: ErrorBody { code: self.code(), message: message.to_string(), hint } };
        let mut response = (self.status(), Json(body)).into_response();
        response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if let Self::RateLimited { retry_after } = self {
            if let Ok(value) = HeaderValue::from_str(&retry_after.to_string()) {
                response.headers_mut().insert(header::RETRY_AFTER, value);
            }
        }
        response
    }
}
