//! 静态落地页：把 `www/` 挂在根路径，`/v1` 与 `/api/v1` 由 API 路由先接住。
//!
//! 页面本体由另一个仓库（CyreneAPIWeb）构建后拷进二进制同目录的 `www/`；这里只做三件事：
//! 真实文件直接返回、其余路径回落 `index.html`（前端路由）、按路径给分层缓存头。
//! `www/` 不存在或没有 `index.html` 时返回统一 JSON 错误体，绝不 panic。

use std::path::{Path, PathBuf};

use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Router,
};
use tower_http::services::{ServeDir, ServeFile};

use crate::error::ApiError;

/// 入口 HTML 每次回源校验，避免部署后浏览器拿旧壳子。
const CACHE_INDEX: &str = "no-cache";
/// 构建产物带内容 hash，可以常年缓存。
const CACHE_ASSETS: &str = "public, max-age=31536000, immutable";
/// 其余静态文件（favicon、robots.txt 等）折中一小时。
const CACHE_OTHER: &str = "public, max-age=3600";

#[derive(Clone)]
struct Site {
    root: PathBuf,
}

/// 作为 `app` 的 fallback：只有 API 路由没接住的请求才会走到这里。
pub fn router(root: PathBuf) -> Router {
    Router::new().fallback(serve).with_state(Site { root })
}

async fn serve(State(site): State<Site>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let method = request.method().clone();
    match ServeDir::new(&site.root).try_call(request).await {
        Ok(response) if response.status() != StatusCode::NOT_FOUND => {
            finish(response.map(Body::new), &path, false)
        }
        // 没有这个文件（乃至整个 www/ 都不存在）：交给前端路由回落 index.html。
        _ => match index(&site.root, method).await {
            Some(response) => finish(response, &path, true),
            None => missing_page(),
        },
    }
}

/// 用同样方法（GET/HEAD）再取一次 `index.html`，取不到返回 None，由调用方给 JSON 错误体。
async fn index(root: &Path, method: Method) -> Option<Response> {
    let mut request = Request::new(Body::empty());
    *request.method_mut() = method;
    match ServeFile::new(root.join("index.html")).try_call(request).await {
        Ok(response) if response.status() != StatusCode::NOT_FOUND => Some(response.map(Body::new)),
        _ => None,
    }
}

/// 分层缓存头。`from_index` 标记这份正文是不是回落出来的入口页。
fn finish(mut response: Response, path: &str, from_index: bool) -> Response {
    let cache = if from_index || path == "/" || path.ends_with("/index.html") {
        CACHE_INDEX
    } else if path.starts_with("/assets/") {
        CACHE_ASSETS
    } else {
        CACHE_OTHER
    };
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    response
}

/// www/ 没部署时也要给调用方一个能读的错误体，且带上与 API 一致的 Content-Type。
fn missing_page() -> Response {
    let mut response = ApiError::NotFound("页面不存在", "www/ 尚未部署，或该路径没有对应文件").into_response();
    response.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
    response
}
