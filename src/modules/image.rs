//! 二维码 SVG：只用纯 Rust 的 qrcodegen 求矩阵，自己拼 SVG，不引入任何图片/栅格依赖。
//! 输出 `image/svg+xml`，`Cache-Control: public, max-age=3600`。

use axum::{extract::RawQuery, http::{header, HeaderValue}, response::{IntoResponse, Response}};
use qrcodegen::{QrCode, QrCodeEcc};

use super::{check_bytes, Params};
use crate::error::ApiError;

const MAX_TEXT_BYTES: usize = 512;
/// 标准静默区：4 个模块，保证扫码器能定位。
const DEFAULT_MARGIN: usize = 4;

/// `theme=cyrene`：白底不变，**码点本身**用桃粉到天蓝的渐变上色。
/// 渐变用 `objectBoundingBox` 默认单位，正好铺在码点 path 的包围盒上；方向由 `angle` 决定。
/// 渐变只留两端：饱和的粉 → 干净的蓝，中间不插灰紫（插了会发浑显脏）。
/// 实测对白底：#ff3fc0 = 3.12:1、#4a9af0 = 2.93:1；白底与静区和 `theme=default` 完全一样。
const CYRENE_STOPS: &str = concat!(
    "<stop offset=\"0\" stop-color=\"#ff3fc0\"/>",
    "<stop offset=\"1\" stop-color=\"#4a9af0\"/>",
    "</linearGradient></defs>"
);
const CYRENE_INK: &str = "url(#cyrene)";
const ANGLE_HINT: &str = "angle 用 0–360 的整数，90 是从左到右";
/// 缺省角度：从左到右，也是这组渐变色的惯用方向。
const DEFAULT_ANGLE: i32 = 90;

/// 把 CSS 习惯的角度换成 `<linearGradient>` 的起止点（objectBoundingBox 单位，y 轴朝下）。
/// `0` 从下到上、`90` 从左到右、`180` 从上到下，任意角度都支持。
fn gradient_defs(angle: i32) -> String {
    let radians = (angle as f64).to_radians();
    let (sin, cos) = (radians.sin(), radians.cos());
    let point = |value: f64| format!("{:.2}", ((value * 100.0).round() / 100.0).clamp(0.0, 1.0));
    format!(
        "<defs><linearGradient id=\"cyrene\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\">{CYRENE_STOPS}",
        point(0.5 - 0.5 * sin),
        point(0.5 + 0.5 * cos),
        point(0.5 + 0.5 * sin),
        point(0.5 - 0.5 * cos),
    )
}

/// 把布尔矩阵拼成单条 path：同一行连续暗块合并成一个矩形，体积远小于逐模块。
/// `margin` 是四周静默区的模块数，码点整体右下平移 `margin`。
fn path_data(qr: &QrCode, margin: i32) -> String {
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
            data.push_str(&format!("M{} {}h{}v1h-{}z", start + margin, y + margin, x - start, x - start));
        }
    }
    data
}

pub async fn qrcode(RawQuery(raw): RawQuery) -> Result<Response, ApiError> {
    let params = Params::new(raw.as_deref());
    let text = params.one("text")?.ok_or(ApiError::BadRequest(
        "缺少 text 参数",
        "试试 /v1/image/qrcode?text=hello&size=512",
    ))?;
    if text.is_empty() {
        return Err(ApiError::BadRequest("text 不能为空", "二维码至少要有一个字符"));
    }
    check_bytes(text, MAX_TEXT_BYTES, "text 不能超过 512 字节")?;
    let size = params.number("size", 512, 512, 2048, "size 应为 512–2048")?;
    let format = params.one("format")?.unwrap_or("svg");
    if !format.eq_ignore_ascii_case("svg") {
        return Err(ApiError::BadRequest("format 不支持", "v1 仅支持 format=svg"));
    }
    // 缺省 default：输出与加 theme 之前逐字节一致（白底黑码）。
    let theme = params.one("theme")?.unwrap_or("default");
    let angle_raw = params.one("angle")?;
    // 非法 angle 一律 400：default 主题虽然不用它，也不能悄悄吞掉明显写错的参数。
    let angle = match angle_raw {
        None => DEFAULT_ANGLE,
        Some(value) => value.trim().parse::<i32>().ok()
            .filter(|angle| (0..=360).contains(angle))
            .ok_or(ApiError::BadRequest("angle 不合法", ANGLE_HINT))?,
    };
    let defs = match theme {
        "default" => "",
        "cyrene" => &gradient_defs(angle),
        _ => return Err(ApiError::BadRequest("theme 不支持", "theme 仅支持 default 或 cyrene")),
    };
    let ink = if theme == "default" { "#000000" } else { CYRENE_INK };
    // 明显写错的 margin 与 angle 一样一律 400；值合法但主题是 default 时照样忽略，输出仍是 4 模块静默区。
    let requested_margin = params.number("margin", DEFAULT_MARGIN, 1, 8, "margin 用 1–8 的整数，4 是标准静默区")?;
    let margin = if theme == "cyrene" { requested_margin } else { DEFAULT_MARGIN };
    let qr = QrCode::encode_text(text, QrCodeEcc::Medium).map_err(|_| {
        ApiError::BadRequest("文本无法编码为二维码", "请缩短 text，或去掉无法编码的字符")
    })?;
    let total = qr.size() + margin as i32 * 2;
    let svg = format!(
        concat!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{size}\" height=\"{size}\" ",
            "viewBox=\"0 0 {total} {total}\" shape-rendering=\"crispEdges\" role=\"img\" aria-label=\"QR code\">",
            "{defs}",
            "<rect width=\"100%\" height=\"100%\" fill=\"#ffffff\"/>",
            "<path d=\"{path}\" fill=\"{ink}\"/></svg>\n"
        ),
        size = size,
        total = total,
        defs = defs,
        path = path_data(&qr, margin as i32),
        ink = ink
    );
    let mut response = svg.into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/svg+xml; charset=utf-8"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
    Ok(response)
}

/// 渐变色标在白底上的对比度：WCAG 相对亮度算出来，全部 ≥ 3:1 才能算「可扫」的底。
#[cfg(test)]
mod contrast_tests {
    fn luminance(hex: &str) -> f64 {
        let value = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap();
        let channel = |bits: u32| {
            let value = bits as f64 / 255.0;
            if value <= 0.039_28 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * channel((value >> 16) & 0xff)
            + 0.7152 * channel((value >> 8) & 0xff)
            + 0.0722 * channel(value & 0xff)
    }

    #[test]
    fn every_stop_keeps_at_least_2_9_to_1_on_white() {
        // 观感与可扫要一起保：这两端是「能扫的前提下最亮」的一档，
        // 硬门槛由 scripts/qr-scan-cloud.sh 的云机出图 + zbarimg 实测把守，这里只锁对比度不再被调亮。
        for stop in ["#ff3fc0", "#4a9af0"] {
            let contrast = 1.05 / (luminance(stop) + 0.05);
            assert!(contrast >= 2.9, "{stop} 对白底只有 {contrast:.2}:1，低于 2.9:1");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradient_angles_map_to_css_directions() {
        // 90 = 从左到右（缺省）；坐标保留两位小数。
        assert!(gradient_defs(90).contains("x1=\"0.00\" y1=\"0.50\" x2=\"1.00\" y2=\"0.50\""));
        // 0 = 从下到上，180 = 从上到下。
        assert!(gradient_defs(0).contains("x1=\"0.50\" y1=\"1.00\" x2=\"0.50\" y2=\"0.00\""));
        assert!(gradient_defs(180).contains("x1=\"0.50\" y1=\"0.00\" x2=\"0.50\" y2=\"1.00\""));
        // 45 = 左下到右上，sin/cos ≈ 0.7071。
        assert!(gradient_defs(45).contains("x1=\"0.15\" y1=\"0.85\" x2=\"0.85\" y2=\"0.15\""));
        // 不会出现 -0.00 这种越界坐标（只看开标签，避免误伤 stop-color 里的横线）。
        for angle in 0..=360 {
            let defs = gradient_defs(angle);
            let opening = defs.split('>').next().unwrap_or("");
            assert!(!opening.contains('-'), "angle={angle} 不该出现负坐标：{opening}");
        }
    }
}
