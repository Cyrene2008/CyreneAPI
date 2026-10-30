//! 二维码 SVG：只用纯 Rust 的 qrcodegen 求矩阵，自己拼 SVG，不引入任何图片/栅格依赖。
//! 输出 `image/svg+xml`，`Cache-Control: public, max-age=3600`。

use axum::{extract::RawQuery, http::{header, HeaderValue}, response::{IntoResponse, Response}};
use qrcodegen::{QrCode, QrCodeEcc};

use super::{check_bytes, Params};
use crate::error::ApiError;

const MAX_TEXT_BYTES: usize = 512;
/// 标准静默区：4 个模块，保证扫码器能定位。
const BORDER: i32 = 4;

/// `theme=cyrene` 的背景：桃粉到天蓝，从左到右。
/// 深灰蓝的码点在两端都有 6.6:1 以上的对比度，扫描器读得稳。
const CYRENE_DEFS: &str = concat!(
    "<defs><linearGradient id=\"cyrene\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"0\">",
    "<stop offset=\"0\" stop-color=\"#ff6ad9\"/>",
    "<stop offset=\"1\" stop-color=\"#72afec\"/>",
    "</linearGradient></defs>"
);
const CYRENE_BACKGROUND: &str = "url(#cyrene)";
const CYRENE_INK: &str = "#1b1b2f";

/// 把布尔矩阵拼成单条 path：同一行连续暗块合并成一个矩形，体积远小于逐模块。
fn path_data(qr: &QrCode) -> String {
    let size = qr.size();
    let mut data = String::new();
    for y in 0..size {
        let mut x = 0;
        while x < size {
            if !qr.get_module(x, y) {
                x += 1;
                continue;
            }
            let start = x;
            while x < size && qr.get_module(x, y) {
                x += 1;
            }
            data.push_str(&format!("M{} {}h{}v1h-{}z", start + BORDER, y + BORDER, x - start, x - start));
        }
    }
    data
}

pub async fn qrcode(RawQuery(raw): RawQuery) -> Result<Response, ApiError> {
    let params = Params::new(raw.as_deref());
    let text = params.one("text")?.ok_or(ApiError::BadRequest(
        "缺少 text 参数",
        "试试 /v1/image/qrcode?text=hello&size=256",
    ))?;
    if text.is_empty() {
        return Err(ApiError::BadRequest("text 不能为空", "二维码至少要有一个字符"));
    }
    check_bytes(text, MAX_TEXT_BYTES, "text 不能超过 512 字节")?;
    let size = params.number("size", 256, 128, 1024, "size 应为 128–1024")?;
    let format = params.one("format")?.unwrap_or("svg");
    if !format.eq_ignore_ascii_case("svg") {
        return Err(ApiError::BadRequest("format 不支持", "v1 仅支持 format=svg"));
    }
    // 缺省 default：输出与加 theme 之前逐字节一致。
    let theme = params.one("theme")?.unwrap_or("default");
    let (defs, background, ink) = match theme {
        "default" => ("", "#ffffff", "#000000"),
        "cyrene" => (CYRENE_DEFS, CYRENE_BACKGROUND, CYRENE_INK),
        _ => return Err(ApiError::BadRequest("theme 不支持", "theme 仅支持 default 或 cyrene")),
    };
    let qr = QrCode::encode_text(text, QrCodeEcc::Medium).map_err(|_| {
        ApiError::BadRequest("文本无法编码为二维码", "请缩短 text，或去掉无法编码的字符")
    })?;
    let total = qr.size() + BORDER * 2;
    let svg = format!(
        concat!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{size}\" height=\"{size}\" ",
            "viewBox=\"0 0 {total} {total}\" shape-rendering=\"crispEdges\" role=\"img\" aria-label=\"QR code\">",
            "{defs}",
            "<rect width=\"100%\" height=\"100%\" fill=\"{background}\"/>",
            "<path d=\"{path}\" fill=\"{ink}\"/></svg>\n"
        ),
        size = size,
        total = total,
        defs = defs,
        background = background,
        path = path_data(&qr),
        ink = ink
    );
    let mut response = svg.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/svg+xml; charset=utf-8"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
    Ok(response)
}
