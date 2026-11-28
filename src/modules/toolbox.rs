//! 不依赖上游的进制、尺寸、URL 组件和配色工具。

use axum::{extract::RawQuery, Json};
use serde::Serialize;

use super::{check_bytes, color, Params};
use crate::error::ApiError;

const DIGITS: &[u8; 36] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";

fn required<'a>(params: &'a Params, key: &str, hint: &'static str) -> Result<&'a str, ApiError> {
    params
        .one(key)?
        .ok_or(ApiError::BadRequest("缺少必填参数", hint))
}

#[derive(Serialize)]
pub struct Radix {
    value: String,
    from: u16,
    to: u16,
    result: String,
}

pub async fn radix(RawQuery(raw): RawQuery) -> Result<Json<Radix>, ApiError> {
    let params = Params::new(raw.as_deref());
    let value = required(
        &params,
        "value",
        "value 是待转换的整数，如 9007199254740993",
    )?;
    let from = params.number("from", 10, 2, 36, "输入进制 from 应为 2–36")? as u16;
    let to = params.number("to", 16, 2, 36, "输出进制 to 应为 2–36")? as u16;
    let digits = value.strip_prefix(['-', '+']).unwrap_or(value);
    if digits.is_empty() || digits.len() > 256 {
        return Err(ApiError::BadRequest(
            "整数位数不合要求",
            "可带正负号，另需 1–256 位 ASCII 数字或字母",
        ));
    }
    // 直接在目标进制的各位上做乘加；输入限长，计算不会被机器整数或 JS 精度截断。
    let mut out = vec![0_u16];
    for ch in digits.chars() {
        let mut carry = ch.to_digit(u32::from(from)).ok_or(ApiError::BadRequest(
            "数字不属于输入进制",
            "请检查 from 与各位数字，不要写 0x 等进制前缀",
        ))? as u16;
        for digit in &mut out {
            let n = *digit * from + carry;
            (*digit, carry) = (n % to, n / to);
        }
        while carry != 0 {
            out.push(carry % to);
            carry /= to;
        }
    }
    let mut result = String::with_capacity(out.len() + 1);
    if value.starts_with('-') && out != [0] {
        result.push('-');
    }
    result.extend(out.iter().rev().map(|&d| char::from(DIGITS[d as usize])));
    Ok(Json(Radix {
        value: value.into(),
        from,
        to,
        result,
    }))
}

#[derive(Serialize)]
pub struct AspectRatio {
    width: u64,
    height: u64,
    ratio_width: u64,
    ratio_height: u64,
    ratio: String,
    scaled_width: u64,
    scaled_height: u64,
}

fn dimension(s: &str) -> Result<u64, ApiError> {
    s.parse::<u64>()
        .ok()
        .filter(|n| (1..=1_000_000).contains(n))
        .ok_or(ApiError::BadRequest(
            "尺寸必须是正整数",
            "宽、高和目标尺寸都应在 1–1000000 像素之间",
        ))
}

pub async fn aspect_ratio(RawQuery(raw): RawQuery) -> Result<Json<AspectRatio>, ApiError> {
    let params = Params::new(raw.as_deref());
    let width = dimension(required(&params, "width", "请传原图宽度 width（像素）")?)?;
    let height = dimension(required(&params, "height", "请传原图高度 height（像素）")?)?;
    let target_width = params.one("target_width")?.map(dimension).transpose()?;
    let target_height = params.one("target_height")?.map(dimension).transpose()?;
    let round_pixels = |n: u64, d: u64| ((n + d / 2) / d).max(1);
    let (scaled_width, scaled_height) = match (target_width, target_height) {
        (None, None) => (width, height),
        (Some(w), None) => (w, round_pixels(w * height, width)),
        (None, Some(h)) => (round_pixels(h * width, height), h),
        _ => {
            return Err(ApiError::BadRequest(
                "目标尺寸冲突",
                "只能指定 target_width 或 target_height 其中一个",
            ))
        }
    };
    let (mut gcd, mut b) = (width, height);
    while b != 0 {
        (gcd, b) = (b, gcd % b);
    }
    let (ratio_width, ratio_height) = (width / gcd, height / gcd);
    Ok(Json(AspectRatio {
        width,
        height,
        ratio_width,
        ratio_height,
        ratio: format!("{ratio_width}:{ratio_height}"),
        scaled_width,
        scaled_height,
    }))
}

// ISO 216 的公称成品尺寸（毫米）；直接用标准表，避免用 √2 反推时在 A1 等规格上差一毫米。
const A_MM: [(u32, u32); 11] = [
    (841, 1189),
    (594, 841),
    (420, 594),
    (297, 420),
    (210, 297),
    (148, 210),
    (105, 148),
    (74, 105),
    (52, 74),
    (37, 52),
    (26, 37),
];
const B_MM: [(u32, u32); 11] = [
    (1000, 1414),
    (707, 1000),
    (500, 707),
    (353, 500),
    (250, 353),
    (176, 250),
    (125, 176),
    (88, 125),
    (62, 88),
    (44, 62),
    (31, 44),
];

#[derive(Serialize)]
pub struct Paper {
    size: String,
    orientation: &'static str,
    dpi: u32,
    width_mm: u32,
    height_mm: u32,
    width_px: u32,
    height_px: u32,
}

pub async fn paper(RawQuery(raw): RawQuery) -> Result<Json<Paper>, ApiError> {
    let params = Params::new(raw.as_deref());
    let size = params.one("size")?.unwrap_or("A4");
    let invalid = || {
        ApiError::BadRequest(
            "无法识别纸张规格",
            "size 支持 ISO 216 的 A0–A10 或 B0–B10，如 A4",
        )
    };
    let (series, suffix) = size.as_bytes().split_first().ok_or_else(invalid)?;
    let table = match series.to_ascii_uppercase() {
        b'A' => &A_MM,
        b'B' => &B_MM,
        _ => return Err(invalid()),
    };
    let idx = match suffix {
        [n @ b'0'..=b'9'] => usize::from(*n - b'0'),
        b"10" => 10,
        _ => return Err(invalid()),
    };
    let (w, h) = table[idx];
    let (orientation, width_mm, height_mm) = match params.one("orientation")?.unwrap_or("portrait")
    {
        "portrait" => ("portrait", w, h),
        "landscape" => ("landscape", h, w),
        _ => {
            return Err(ApiError::BadRequest(
                "纸张方向不正确",
                "orientation 可选 portrait（竖版）或 landscape（横版）",
            ))
        }
    };
    let dpi = params.number("dpi", 300, 1, 2400, "dpi 应为 1–2400 的整数")? as u32;
    // 1 英寸 = 25.4 mm，用整数做四舍五入，避免临界值的浮点误差。
    let px = |mm| (mm * dpi * 10 + 127u32) / 254;
    Ok(Json(Paper {
        size: size.to_ascii_uppercase(),
        orientation,
        dpi,
        width_mm,
        height_mm,
        width_px: px(width_mm),
        height_px: px(height_mm),
    }))
}

fn decode_component(value: &str) -> Result<String, ApiError> {
    let mut bytes = value.bytes();
    let mut out = Vec::with_capacity(value.len());
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let mut nibble = || {
                bytes
                    .next()
                    .and_then(|b| char::from(b).to_digit(16))
                    .map(|n| n as u8)
                    .ok_or(ApiError::BadRequest(
                        "无效的百分号转义",
                        "每个 % 后面必须有两位十六进制数字，如 %2B",
                    ))
            };
            out.push((nibble()? << 4) | nibble()?);
        } else {
            out.push(byte);
        }
    }
    String::from_utf8(out).map_err(|_| {
        ApiError::BadRequest(
            "解码结果不是 UTF-8",
            "请传入按 UTF-8 编码的文本，如 %E6%98%94",
        )
    })
}

fn encode_component(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.push(char::from(DIGITS[(b >> 4) as usize]));
            out.push(char::from(DIGITS[(b & 15) as usize]));
        }
    }
    out
}

#[derive(Serialize)]
pub struct UrlCodec {
    mode: &'static str,
    result: String,
    input_bytes: usize,
    output_bytes: usize,
}

pub async fn url_codec(RawQuery(raw): RawQuery) -> Result<Json<UrlCodec>, ApiError> {
    let raw = raw.as_deref().unwrap_or("");
    check_bytes(raw, 16_384, "URL 查询过长，请限制在 16384 字节以内")?;
    // 通用表单解析器会把非法 UTF-8 替换成 U+FFFD；这里要能精确往返，先严格检查传输层。
    decode_component(raw)?;
    let params = Params::new(Some(raw));
    let input = required(
        &params,
        "text",
        "请传 text；手写 URL 时把组件中的 % 再写作 %25、加号写作 %2B",
    )?;
    check_bytes(input, 4096, "text 最多 4096 个 UTF-8 字节")?;
    let (mode, result) = match params.one("mode")?.unwrap_or("encode") {
        "encode" => ("encode", encode_component(input)),
        "decode" => ("decode", decode_component(input)?),
        _ => {
            return Err(ApiError::BadRequest(
                "不支持的 URL 编解码模式",
                "mode 仅支持 encode 或 decode",
            ))
        }
    };
    Ok(Json(UrlCodec {
        mode,
        input_bytes: input.len(),
        output_bytes: result.len(),
        result,
    }))
}

#[derive(Serialize)]
struct Grades {
    aa: bool,
    aaa: bool,
}

#[derive(Serialize)]
pub struct Contrast {
    foreground: String,
    background: String,
    ratio: f64,
    normal: Grades,
    large: Grades,
}

fn opaque_color(value: &str) -> Result<(String, f64), ApiError> {
    let hint = "请用不透明的 #RGB、#RRGGBB 或中英文色名，如 #336699、白";
    check_bytes(value, 64, hint)?;
    let s = value.trim();
    // 通用颜色转换允许丢弃 alpha；可读性评估不能忽略背景合成，所以这里只收不透明色值。
    if s.contains('(')
        || s.strip_prefix('#')
            .is_some_and(|hex| !hex.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(ApiError::BadRequest("对比度需要不透明色值", hint));
    }
    let (rgb, _) = color::parse_color(s).map_err(|_| ApiError::BadRequest("无法识别颜色", hint))?;
    let luminance = color::relative_luminance((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
    Ok((format!("#{rgb:06x}"), luminance))
}

pub async fn contrast(RawQuery(raw): RawQuery) -> Result<Json<Contrast>, ApiError> {
    let params = Params::new(raw.as_deref());
    let (foreground, a) = opaque_color(required(
        &params,
        "foreground",
        "请传文字颜色 foreground，如 #333",
    )?)?;
    let (background, b) = opaque_color(required(
        &params,
        "background",
        "请传背景颜色 background，如 white",
    )?)?;
    let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
    Ok(Json(Contrast {
        foreground,
        background,
        ratio,
        normal: Grades {
            aa: ratio >= 4.5,
            aaa: ratio >= 7.0,
        },
        large: Grades {
            aa: ratio >= 3.0,
            aaa: ratio >= 4.5,
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(s: &str) -> RawQuery {
        RawQuery(Some(s.into()))
    }

    #[tokio::test]
    async fn radix_is_exact_past_machine_integer_and_javascript_limits() {
        let huge = "340282366920938463463374607431768211456"; // 2^128
        let hex = format!("1{}", "0".repeat(32));
        assert_eq!(
            radix(query(&format!("value={huge}"))).await.unwrap().result,
            hex
        );
        assert_eq!(
            radix(query(&format!("value=-{hex}&from=16&to=10")))
                .await
                .unwrap()
                .result,
            format!("-{huge}")
        );
        assert_eq!(
            radix(query("value=9007199254740993")).await.unwrap().result,
            "20000000000001"
        );
        assert_eq!(
            radix(query("value=-000&from=2&to=36"))
                .await
                .unwrap()
                .result,
            "0"
        );
        assert_eq!(
            radix(query("value=zz&from=36&to=10")).await.unwrap().result,
            "1295"
        );
        assert!(radix(query("value=2&from=2")).await.is_err());
        assert!(radix(query(&format!("value={}", "1".repeat(257))))
            .await
            .is_err());
    }

    #[tokio::test]
    async fn aspect_ratio_preserves_both_orientation_and_integer_rounding() {
        let hd = aspect_ratio(query("width=1920&height=1080&target_height=225"))
            .await
            .unwrap();
        assert_eq!(
            (hd.ratio.as_str(), hd.scaled_width, hd.scaled_height),
            ("16:9", 400, 225)
        );
        let tie = aspect_ratio(query("width=2&height=3&target_width=1"))
            .await
            .unwrap();
        assert_eq!((tie.scaled_width, tie.scaled_height), (1, 2));
        let thin = aspect_ratio(query("width=1000000&height=1&target_width=1"))
            .await
            .unwrap();
        assert_eq!(thin.scaled_height, 1);
        let long = aspect_ratio(query("width=1000000&height=1&target_height=1000000"))
            .await
            .unwrap();
        assert_eq!(long.scaled_width, 1_000_000_000_000);
        assert!(
            aspect_ratio(query("width=1&height=2&target_width=5&target_height=5"))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn paper_uses_iso_dimensions_and_dpi_not_jis_sizes() {
        let a4 = paper(RawQuery(None)).await.unwrap();
        assert_eq!(
            (a4.width_mm, a4.height_mm, a4.width_px, a4.height_px),
            (210, 297, 2480, 3508)
        );
        let b5 = paper(query("size=b5&orientation=landscape&dpi=254"))
            .await
            .unwrap();
        assert_eq!(
            (b5.width_mm, b5.height_mm, b5.width_px, b5.height_px),
            (250, 176, 2500, 1760)
        );
        assert!(paper(query("size=A01")).await.is_err());
        assert!(paper(query("size=B11")).await.is_err());
        assert!(paper(query("dpi=2401")).await.is_err());
    }

    #[tokio::test]
    async fn url_codec_round_trips_utf8_without_silently_fixing_bad_input() {
        let form = |mode, text| {
            RawQuery(Some(
                url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("mode", mode)
                    .append_pair("text", text)
                    .finish(),
            ))
        };
        let encoded = url_codec(form("encode", "昔 +/%~")).await.unwrap();
        assert_eq!(encoded.result, "%E6%98%94%20%2B%2F%25~");
        let decoded = url_codec(form("decode", &encoded.result)).await.unwrap();
        assert_eq!(decoded.result, "昔 +/%~");
        assert_eq!(encoded.input_bytes, decoded.output_bytes);
        // 查询层的 %2B 传入字面加号，查询层裸 + 传入空格；组件解码本身不再把加号换成空格。
        assert_eq!(
            url_codec(query("mode=decode&text=a%2Bb+c"))
                .await
                .unwrap()
                .result,
            "a+b c"
        );
        for raw in [
            "text=%AF",
            "text=%Q0",
            "text=%",
            "mode=decode&text=%25FF",
            "mode=decode&text=%25F0%259F",
        ] {
            assert!(url_codec(query(raw)).await.is_err(), "{raw}");
        }
    }

    #[tokio::test]
    async fn wcag_uses_unrounded_thresholds_and_opaque_colors() {
        let high = contrast(query("foreground=white&background=%23000"))
            .await
            .unwrap();
        assert_eq!(high.background, "#000000");
        assert_eq!(high.ratio, 21.0);
        assert!(high.normal.aaa && high.large.aaa);
        let close = contrast(query("foreground=%2364798e&background=white"))
            .await
            .unwrap();
        assert!((close.ratio - 4.499280728245922).abs() < 1e-12);
        assert!(!close.normal.aa && close.large.aa && !close.large.aaa);
        assert!(
            contrast(query("foreground=rgba(0,0,0,0.5)&background=white"))
                .await
                .is_err()
        );
    }
}
