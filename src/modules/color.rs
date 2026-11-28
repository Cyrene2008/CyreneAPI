//! 颜色格式互转：`#ff6ad9`、`rgb(255,106,217)`、`hsl(…)`、`hsv(…)` 与常见中英文色名。
//! 输入一种写法，输出 hex / rgb / hsl / hsv 四份 + 亮度，纯本地计算。

use axum::{extract::RawQuery, Json};
use serde::Serialize;

use super::Params;
use crate::error::ApiError;

/// 常见色名：英文名、中文名、十六进制。够日常配色与「这个词是什么颜色」用。
const NAMED: &[(&str, &str, u32)] = &[
    ("red", "红", 0xff0000),
    ("orange", "橙", 0xffa500),
    ("yellow", "黄", 0xffff00),
    ("green", "绿", 0x008000),
    ("lime", "黄绿", 0x00ff00),
    ("cyan", "青", 0x00ffff),
    ("blue", "蓝", 0x0000ff),
    ("navy", "藏青", 0x000080),
    ("purple", "紫", 0x800080),
    ("pink", "粉", 0xffc0cb),
    ("brown", "棕", 0xa52a2a),
    ("black", "黑", 0x000000),
    ("white", "白", 0xffffff),
    ("gray", "灰", 0x808080),
    ("silver", "银", 0xc0c0c0),
    ("gold", "金", 0xffd700),
    ("teal", "青绿", 0x008080),
    ("olive", "橄榄", 0x808000),
    ("maroon", "栗", 0x800000),
    ("indigo", "靛", 0x4b0082),
    ("violet", "紫罗兰", 0xee82ee),
    ("beige", "米色", 0xf5f5dc),
    ("coral", "珊瑚", 0xff7f50),
    ("skyblue", "天蓝", 0x87ceeb),
];

#[derive(Serialize)]
pub struct ColorResponse {
    input: String,
    name: Option<&'static str>,
    hex: String,
    rgb: Rgb,
    rgb_text: String,
    hsl: Hsl,
    hsl_text: String,
    hsv: Hsv,
    hsv_text: String,
    /// WCAG 相对亮度，0–1，用来算对比度。
    luminance: f64,
    /// 感知亮度 0–255（YIQ），用来决定深色背景上该配白字还是黑字。
    brightness: u8,
    is_dark: bool,
    to: &'static str,
    text: String,
}

#[derive(Serialize)]
pub struct Rgb {
    r: u8,
    g: u8,
    b: u8,
}

#[derive(Serialize)]
pub struct Hsl {
    h: f64,
    s: f64,
    l: f64,
}

#[derive(Serialize)]
pub struct Hsv {
    h: f64,
    s: f64,
    v: f64,
}

fn named(hex: u32) -> Option<&'static str> {
    NAMED.iter().find(|(_, _, value)| *value == hex).map(|(name, _, _)| *name)
}

fn parse_hex(text: &str) -> Option<u32> {
    let digits = text.strip_prefix('#')?;
    let expanded = match digits.len() {
        3 => digits.chars().flat_map(|ch| [ch, ch]).collect::<String>(),
        6 => digits.to_string(),
        _ => return None,
    };
    u32::from_str_radix(&expanded, 16).ok()
}

/// 拆 `rgb(1, 2, 3)` 这类函数写法：返回函数名与参数原文。
fn split_function(text: &str) -> Option<(&str, &str)> {
    let open = text.find('(')?;
    let inner = text.get(open + 1..)?.strip_suffix(')')?;
    Some((text.get(..open)?.trim(), inner))
}

fn parse_number(raw: &str) -> Option<f64> {
    raw.trim().trim_end_matches('%').trim().parse::<f64>().ok()
}

fn parse_rgb(inner: &str) -> Option<u32> {
    let parts: Vec<&str> = inner.split([',', '/', ' ']).filter(|part| !part.trim().is_empty()).collect();
    if parts.len() < 3 {
        return None;
    }
    let mut channels = [0f64; 3];
    for (index, part) in parts.iter().take(3).enumerate() {
        let value = parse_number(part)?;
        if !(0.0..=255.0).contains(&value) {
            return None;
        }
        channels[index] = value;
    }
    // 第四位是 alpha：只处理不透明颜色，给了也忽略。
    Some(((channels[0] as u32) << 16) | ((channels[1] as u32) << 8) | channels[2] as u32)
}

fn parse_hsl(inner: &str) -> Option<u32> {
    let parts: Vec<&str> = inner.split([',', '/', ' ']).filter(|part| !part.trim().is_empty()).collect();
    if parts.len() < 3 {
        return None;
    }
    let h = parse_number(parts[0])?;
    let s = parse_number(parts[1])?;
    let l = parse_number(parts[2])?;
    if !(0.0..=360.0).contains(&h) || !(0.0..=100.0).contains(&s) || !(0.0..=100.0).contains(&l) {
        return None;
    }
    Some(hsl_to_rgb(h, s, l))
}

fn parse_hsv(inner: &str) -> Option<u32> {
    let parts: Vec<&str> = inner.split([',', '/', ' ']).filter(|part| !part.trim().is_empty()).collect();
    if parts.len() < 3 {
        return None;
    }
    let h = parse_number(parts[0])?;
    let s = parse_number(parts[1])?;
    let v = parse_number(parts[2])?;
    if !(0.0..=360.0).contains(&h) || !(0.0..=100.0).contains(&s) || !(0.0..=100.0).contains(&v) {
        return None;
    }
    Some(hsv_to_rgb(h, s, v))
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> u32 {
    let s = s / 100.0;
    let l = l / 100.0;
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let h = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let channel = |value: f64| ((value + m).clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(r) << 16) | (channel(g) << 8) | channel(b)
}

fn hsv_to_rgb(h: f64, s: f64, v: f64) -> u32 {
    let s = s / 100.0;
    let v = v / 100.0;
    let c = v * s;
    let h = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let channel = |value: f64| ((value + m).clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(r) << 16) | (channel(g) << 8) | channel(b)
}

/// 输入解析：先看色名，再按前缀分辨 hex / rgb / hsl / hsv。
pub(super) fn parse_color(raw: &str) -> Result<(u32, Option<&'static str>), ApiError> {
    let text = raw.trim().to_lowercase();
    if text.is_empty() {
        return Err(ApiError::BadRequest("缺少 value 参数", "试试 /v1/color?value=%23ff6ad9&to=hex"));
    }
    if let Some((name, _, value)) = NAMED.iter().find(|(en, zh, _)| *en == text || *zh == text) {
        return Ok((*value, Some(*name)));
    }
    if text.starts_with('#') {
        return parse_hex(&text)
            .map(|value| (value, named(value)))
            .ok_or(ApiError::BadRequest(
                "hex 颜色格式错误",
                "支持 #rgb 或 #rrggbb，如 #ff6ad9",
            ));
    }
    if let Some((function, inner)) = split_function(&text) {
        let parsed = match function {
            "rgb" | "rgba" => parse_rgb(inner),
            "hsl" | "hsla" => parse_hsl(inner),
            "hsv" | "hsb" => parse_hsv(inner),
            _ => None,
        };
        return parsed.map(|value| (value, named(value))).ok_or(ApiError::BadRequest(
            "颜色格式错误",
            "支持 #ff6ad9、rgb(255,106,217)、hsl(315,100%,71%)、hsv(315,58%,100%) 或常见中英文色名",
        ));
    }
    Err(ApiError::BadRequest(
        "颜色没有认出来",
        "支持 #ff6ad9、rgb(255,106,217)、hsl(315,100%,71%)、hsv(315,58%,100%) 或 red、红 这类色名",
    ))
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let (r, g, b) = (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let lightness = (max + min) / 2.0;
    let delta = max - min;
    if delta == 0.0 {
        return (0.0, 0.0, lightness * 100.0);
    }
    let saturation = delta / (1.0 - (2.0 * lightness - 1.0).abs());
    let hue = if max == r {
        60.0 * (((g - b) / delta) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    (hue.rem_euclid(360.0), saturation * 100.0, lightness * 100.0)
}

fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let (r, g, b) = (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let hue = if delta == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / delta) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    let saturation = if max == 0.0 { 0.0 } else { delta / max };
    (hue.rem_euclid(360.0), saturation * 100.0, max * 100.0)
}

/// WCAG 相对亮度：先做 sRGB 反伽马，再按 0.2126/0.7152/0.0722 加权。
pub(super) fn relative_luminance(r: u8, g: u8, b: u8) -> f64 {
    let channel = |value: u8| {
        let value = value as f64 / 255.0;
        if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn hex_text(rgb: u32) -> String {
    format!("#{:06x}", rgb)
}

fn rgb_text(r: u8, g: u8, b: u8) -> String {
    format!("rgb({r}, {g}, {b})")
}

fn hsl_text(h: f64, s: f64, l: f64) -> String {
    format!("hsl({}, {}%, {}%)", round1(h), round1(s), round1(l))
}

fn hsv_text(h: f64, s: f64, v: f64) -> String {
    format!("hsv({}, {}%, {}%)", round1(h), round1(s), round1(v))
}

pub async fn get(RawQuery(raw): RawQuery) -> Result<Json<ColorResponse>, ApiError> {
    let params = Params::new(raw.as_deref());
    let value = params.one("value")?.ok_or(ApiError::BadRequest(
        "缺少 value 参数",
        "试试 /v1/color?value=%23ff6ad9&to=hex",
    ))?;
    let to = params.one("to")?.unwrap_or("hex").trim().to_lowercase();
    if !matches!(to.as_str(), "hex" | "rgb" | "hsl" | "hsv") {
        return Err(ApiError::BadRequest("to 不支持", "to 仅支持 hex、rgb、hsl、hsv"));
    }
    let (packed, name) = parse_color(value)?;
    let (r, g, b) = (
        ((packed >> 16) & 0xff) as u8,
        ((packed >> 8) & 0xff) as u8,
        (packed & 0xff) as u8,
    );
    let (h1, s1, l1) = rgb_to_hsl(r, g, b);
    let (h2, s2, v2) = rgb_to_hsv(r, g, b);
    let luminance = relative_luminance(r, g, b);
    let brightness = (0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64).round() as u8;
    let text = match to.as_str() {
        "rgb" => rgb_text(r, g, b),
        "hsl" => hsl_text(h1, s1, l1),
        "hsv" => hsv_text(h2, s2, v2),
        _ => hex_text(packed),
    };
    Ok(Json(ColorResponse {
        input: value.to_string(),
        name,
        hex: hex_text(packed),
        rgb: Rgb { r, g, b },
        rgb_text: rgb_text(r, g, b),
        hsl: Hsl { h: round1(h1), s: round1(s1), l: round1(l1) },
        hsl_text: hsl_text(h1, s1, l1),
        hsv: Hsv { h: round1(h2), s: round1(s2), v: round1(v2) },
        hsv_text: hsv_text(h2, s2, v2),
        luminance: (luminance * 1000.0).round() / 1000.0,
        brightness,
        // 感知亮度低于 128 就算深色：这类底上配白字更好读。
        is_dark: brightness < 128,
        to: match to.as_str() {
            "rgb" => "rgb",
            "hsl" => "hsl",
            "hsv" => "hsv",
            _ => "hex",
        },
        text,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_and_function_forms_agree() {
        for input in ["#ff6ad9", "#FF6AD9", "rgb(255,106,217)", "rgb(255, 106, 217)", "rgba(255,106,217,1)"] {
            let (packed, _) = parse_color(input).unwrap();
            assert_eq!(hex_text(packed), "#ff6ad9", "输入 {input}");
        }
        // hsl 与 rgb 双向：纯红是 h=0、s=100%、l=50%。
        assert_eq!(hex_text(parse_color("hsl(0,100%,50%)").unwrap().0), "#ff0000");
        assert_eq!(hex_text(parse_color("hsv(120,100%,100%)").unwrap().0), "#00ff00");
        let (packed, _) = parse_color("#ff6ad9").unwrap();
        let (h, s, l) = rgb_to_hsl((packed >> 16) as u8, ((packed >> 8) & 0xff) as u8, packed as u8);
        assert!((h - 315.3).abs() < 0.2, "h = {h}");
        assert!((s - 100.0).abs() < 0.2, "s = {s}");
        assert!((l - 70.8).abs() < 0.2, "l = {l}");
    }

    #[test]
    fn named_colors_work_in_both_languages() {
        assert_eq!(parse_color("red").unwrap(), (0xff0000, Some("red")));
        assert_eq!(parse_color("红").unwrap(), (0xff0000, Some("red")));
        assert_eq!(parse_color("#0000ff").unwrap().1, Some("blue"));
        assert!(parse_color("蓝紫").is_err());
    }

    #[test]
    fn lightness_and_darkness_are_reported() {
        let (packed, _) = parse_color("#ff6ad9").unwrap();
        let (r, g, b) = ((packed >> 16) as u8, ((packed >> 8) & 0xff) as u8, packed as u8);
        let luminance = relative_luminance(r, g, b);
        assert!(luminance > 0.2 && luminance < 0.6, "luminance = {luminance}");
        let brightness = 0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64;
        assert!(brightness >= 128.0, "brightness = {brightness}");
        let (black, _) = parse_color("black").unwrap();
        assert_eq!(relative_luminance((black >> 16) as u8, (black >> 8) as u8, black as u8), 0.0);
    }

    #[test]
    fn malformed_values_are_rejected() {
        for input in ["", "#12", "#gggggg", "rgb(300,0,0)", "hsl(400,10%,10%)", "rgb(1,2)", "紫色"] {
            assert!(parse_color(input).is_err(), "输入 {input} 应报错");
        }
    }
}
