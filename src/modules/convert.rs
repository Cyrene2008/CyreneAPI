//! JSON 转换：合法 JSON 按 indent 格式化（0 即压缩），非法只报行列号与类别。
//! 错误信息**绝不回显原文**，避免把调用方的自由文本带进日志或响应。

use axum::{extract::RawQuery, Json};
use serde::Serialize;
use serde_json::ser::PrettyFormatter;
use serde_json::Value;

use super::{check_bytes, Params};
use crate::error::ApiError;

const MAX_TEXT_BYTES: usize = 8192;

#[derive(Serialize)]
pub struct JsonResponse {
    indent: usize,
    input_bytes: usize,
    output_bytes: usize,
    json: String,
}

/// serde_json 的错误类别翻译成人话；不回显原文，只给位置与类别。
fn category(error: &serde_json::Error) -> &'static str {
    use serde_json::error::Category;
    match error.classify() {
        Category::Io => "读取失败",
        Category::Syntax => "语法错误",
        Category::Data => "数据结构不符",
        Category::Eof => "内容提前结束",
    }
}

fn render(value: &Value, indent: usize) -> Result<String, ApiError> {
    if indent == 0 {
        return Ok(serde_json::to_string(value).map_err(|_| ApiError::Internal)?);
    }
    let padding = vec![b' '; indent];
    let mut buffer = Vec::new();
    let formatter = PrettyFormatter::with_indent(&padding);
    let mut serializer = serde_json::Serializer::with_formatter(&mut buffer, formatter);
    value.serialize(&mut serializer).map_err(|_| ApiError::Internal)?;
    String::from_utf8(buffer).map_err(|_| ApiError::Internal)
}

pub async fn json(RawQuery(raw): RawQuery) -> Result<Json<JsonResponse>, ApiError> {
    let params = Params::new(raw.as_deref());
    let text = params.one("text")?.ok_or(ApiError::BadRequest(
        "缺少 text 参数",
        "试试 /v1/convert/json?text=%7B%22a%22%3A1%7D&indent=2",
    ))?;
    check_bytes(text, MAX_TEXT_BYTES, "text 不能超过 8192 字节")?;
    // 缺省 2 空格格式化；indent=0 即压缩成单行。
    let indent = params.number("indent", 2, 0, 8, "indent 应为 0–8")?;
    let value: Value = serde_json::from_str(text).map_err(|error| {
        ApiError::Invalid(
            format!(
                "JSON 非法：第 {} 行第 {} 列（{}）",
                error.line(),
                error.column(),
                category(&error)
            ),
            "请检查引号、逗号与括号是否配对；原文不会回显",
        )
    })?;
    let json = render(&value, indent)?;
    Ok(Json(JsonResponse { indent, input_bytes: text.len(), output_bytes: json.len(), json }))
}

#[derive(Serialize)]
pub struct UnitsResponse {
    kind: &'static str,
    value: f64,
    from: &'static str,
    from_name: &'static str,
    to: &'static str,
    to_name: &'static str,
    result: f64,
}

/// 一个单位：规范名 + 别名 + 中文名 + 换算到基准单位的系数（温度另算，走仿射变换）。
struct UnitDef {
    key: &'static str,
    aliases: &'static [&'static str],
    name: &'static str,
    factor: f64,
}

const LENGTH: &[UnitDef] = &[
    UnitDef { key: "m", aliases: &["meter", "meters", "metre", "metres", "米"], name: "米", factor: 1.0 },
    UnitDef { key: "km", aliases: &["kilometer", "kilometers", "kilometre", "kilometres", "公里"], name: "公里", factor: 1000.0 },
    UnitDef { key: "cm", aliases: &["centimeter", "centimeters", "厘米"], name: "厘米", factor: 0.01 },
    UnitDef { key: "mm", aliases: &["millimeter", "millimeters", "毫米"], name: "毫米", factor: 0.001 },
    UnitDef { key: "mile", aliases: &["miles", "英里"], name: "英里", factor: 1609.344 },
    UnitDef { key: "yard", aliases: &["yards", "码"], name: "码", factor: 0.9144 },
    UnitDef { key: "foot", aliases: &["feet", "ft", "英尺"], name: "英尺", factor: 0.3048 },
    UnitDef { key: "inch", aliases: &["inches", "in", "英寸"], name: "英寸", factor: 0.0254 },
];

const WEIGHT: &[UnitDef] = &[
    UnitDef { key: "kg", aliases: &["kilogram", "kilograms", "千克", "公斤"], name: "千克", factor: 1.0 },
    UnitDef { key: "g", aliases: &["gram", "grams", "克"], name: "克", factor: 0.001 },
    UnitDef { key: "t", aliases: &["ton", "tons", "tonne", "tonnes", "吨"], name: "吨", factor: 1000.0 },
    UnitDef { key: "lb", aliases: &["lbs", "pound", "pounds", "磅"], name: "磅", factor: 0.453_592_37 },
    UnitDef { key: "oz", aliases: &["ounce", "ounces", "盎司"], name: "盎司", factor: 0.028_349_523_125 },
];

const TEMPERATURE: &[UnitDef] = &[
    UnitDef { key: "c", aliases: &["celsius", "℃", "°c", "摄氏度"], name: "摄氏度", factor: 1.0 },
    UnitDef { key: "f", aliases: &["fahrenheit", "℉", "°f", "华氏度"], name: "华氏度", factor: 1.0 },
    UnitDef { key: "k", aliases: &["kelvin", "开尔文"], name: "开尔文", factor: 1.0 },
];

const AREA: &[UnitDef] = &[
    UnitDef { key: "m2", aliases: &["sqm", "m²", "平方米"], name: "平方米", factor: 1.0 },
    UnitDef { key: "km2", aliases: &["sqkm", "km²", "平方公里"], name: "平方公里", factor: 1_000_000.0 },
    UnitDef { key: "ha", aliases: &["hectare", "hectares", "公顷"], name: "公顷", factor: 10_000.0 },
    UnitDef { key: "mu", aliases: &["亩"], name: "亩", factor: 2000.0 / 3.0 },
];

const VOLUME: &[UnitDef] = &[
    UnitDef { key: "l", aliases: &["liter", "liters", "litre", "litres", "升"], name: "升", factor: 1.0 },
    UnitDef { key: "ml", aliases: &["milliliter", "milliliters", "毫升"], name: "毫升", factor: 0.001 },
    UnitDef { key: "m3", aliases: &["cubicmeter", "m³", "立方米"], name: "立方米", factor: 1000.0 },
];

/// 数据量按 1024 进位（KiB 语义），和文件管理器看到的数字一致。
const DATA: &[UnitDef] = &[
    UnitDef { key: "b", aliases: &["byte", "bytes", "字节"], name: "字节", factor: 1.0 },
    UnitDef { key: "kb", aliases: &["kilobyte", "kilobytes", "千字节"], name: "千字节", factor: 1024.0 },
    UnitDef { key: "mb", aliases: &["megabyte", "megabytes", "兆字节"], name: "兆字节", factor: 1_048_576.0 },
    UnitDef { key: "gb", aliases: &["gigabyte", "gigabytes", "吉字节"], name: "吉字节", factor: 1_073_741_824.0 },
    UnitDef { key: "tb", aliases: &["terabyte", "terabytes", "太字节"], name: "太字节", factor: 1_099_511_627_776.0 },
];

const SPEED: &[UnitDef] = &[
    UnitDef { key: "mps", aliases: &["m/s", "米每秒"], name: "米每秒", factor: 1.0 },
    UnitDef { key: "kmph", aliases: &["km/h", "kph", "公里每小时"], name: "公里每小时", factor: 1.0 / 3.6 },
    UnitDef { key: "mph", aliases: &["mi/h", "英里每小时"], name: "英里每小时", factor: 0.447_04 },
];

fn units_of(kind: &str) -> Option<&'static [UnitDef]> {
    match kind {
        "length" => Some(LENGTH),
        "weight" => Some(WEIGHT),
        "temperature" => Some(TEMPERATURE),
        "area" => Some(AREA),
        "volume" => Some(VOLUME),
        "data" => Some(DATA),
        "speed" => Some(SPEED),
        _ => None,
    }
}

/// 该 kind 支持的单位清单，错误提示里直接列出来。
fn units_hint(kind: &str) -> &'static str {
    match kind {
        "length" => "length 支持 m、km、cm、mm、mile、yard、foot、inch（也认 meters、米 这类别名）",
        "weight" => "weight 支持 kg、g、t、lb、oz",
        "temperature" => "temperature 支持 c、f、k",
        "area" => "area 支持 m2、km2、ha、mu",
        "volume" => "volume 支持 l、ml、m3",
        "data" => "data 支持 b、kb、mb、gb、tb（按 1024 进位）",
        "speed" => "speed 支持 mps、kmph、mph",
        _ => "kind 仅支持 length、weight、temperature、area、volume、data、speed",
    }
}

fn find_unit(kind: &str, raw: &str) -> Result<&'static UnitDef, ApiError> {
    let wanted = raw.trim().to_lowercase();
    let units = units_of(kind).ok_or(ApiError::BadRequest("kind 不支持", units_hint(kind)))?;
    units
        .iter()
        .find(|unit| unit.key == wanted || unit.aliases.iter().any(|alias| *alias == wanted))
        .ok_or_else(|| {
            ApiError::Invalid(
                format!("{kind} 不支持单位 {raw}"),
                units_hint(kind),
            )
        })
}

/// 12 位有效数字，去掉 `0.30000000000000004` 这类浮点尾巴。
fn tidy(value: f64) -> f64 {
    if value == 0.0 || !value.is_finite() {
        return value;
    }
    let magnitude = value.abs().log10().floor();
    let factor = 10f64.powi(11 - magnitude as i32);
    (value * factor).round() / factor
}

fn to_celsius(value: f64, unit: &str) -> f64 {
    match unit {
        "f" => (value - 32.0) * 5.0 / 9.0,
        "k" => value - 273.15,
        _ => value,
    }
}

fn from_celsius(value: f64, unit: &str) -> f64 {
    match unit {
        "f" => value * 9.0 / 5.0 + 32.0,
        "k" => value + 273.15,
        _ => value,
    }
}

pub async fn units(RawQuery(raw): RawQuery) -> Result<Json<UnitsResponse>, ApiError> {
    let params = Params::new(raw.as_deref());
    let value_raw = params.one("value")?.ok_or(ApiError::BadRequest(
        "缺少 value 参数",
        "试试 /v1/convert/units?value=1&from=km&to=mile&kind=length",
    ))?;
    let value: f64 = value_raw.trim().parse().map_err(|_| {
        ApiError::BadRequest("value 不是数字", "value 需为十进制数字，如 1、2.5、-40")
    })?;
    if !value.is_finite() {
        return Err(ApiError::BadRequest("value 不是有限数字", "不支持 NaN 与无穷大"));
    }
    let from_raw = params.one("from")?.ok_or(ApiError::BadRequest(
        "缺少 from 参数",
        "试试 /v1/convert/units?value=1&from=km&to=mile&kind=length",
    ))?;
    let to_raw = params.one("to")?.ok_or(ApiError::BadRequest(
        "缺少 to 参数",
        "试试 /v1/convert/units?value=1&from=km&to=mile&kind=length",
    ))?;
    let kind = params.one("kind")?.unwrap_or("length").trim().to_lowercase();
    if units_of(&kind).is_none() {
        return Err(ApiError::BadRequest("kind 不支持", units_hint(&kind)));
    }
    let from = find_unit(&kind, from_raw)?;
    let to = find_unit(&kind, to_raw)?;

    let result = if kind == "temperature" {
        from_celsius(to_celsius(value, from.key), to.key)
    } else {
        value * from.factor / to.factor
    };
    Ok(Json(UnitsResponse {
        kind: match kind.as_str() {
            "length" => "length",
            "weight" => "weight",
            "temperature" => "temperature",
            "area" => "area",
            "volume" => "volume",
            "data" => "data",
            _ => "speed",
        },
        value,
        from: from.key,
        from_name: from.name,
        to: to.key,
        to_name: to.name,
        result: tidy(result),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_tables_convert_through_the_base_unit() {
        assert_eq!(tidy(1.0 * 1000.0 / 1609.344), tidy(0.621_371_192_237_334));
        assert_eq!(tidy(1.0 * 1_099_511_627_776.0 / 1_048_576.0), 1_048_576.0);
        assert!((tidy(1.0 * (2000.0 / 3.0)) - 666.666_666_667).abs() < 1e-6);
    }

    #[test]
    fn temperature_is_affine() {
        assert!((to_celsius(32.0, "f") - 0.0).abs() < 1e-9);
        assert!((from_celsius(100.0, "f") - 212.0).abs() < 1e-9);
        assert!((to_celsius(273.15, "k") - 0.0).abs() < 1e-9);
        assert!((from_celsius(0.0, "k") - 273.15).abs() < 1e-9);
    }

    #[test]
    fn tidy_strips_binary_noise() {
        assert_eq!(tidy(0.1 + 0.2), 0.3);
        assert_eq!(tidy(0.0), 0.0);
        assert_eq!(tidy(-1.5), -1.5);
    }
}

#[cfg(test)]
mod json_tests {
    use super::*;

    #[test]
    fn indentation_and_key_order_are_preserved() {
        let value: Value = serde_json::from_str(r#"{"b":1,"a":[2,3]}"#).unwrap();
        assert_eq!(render(&value, 0).unwrap(), r#"{"b":1,"a":[2,3]}"#);
        assert_eq!(render(&value, 2).unwrap(), "{\n  \"b\": 1,\n  \"a\": [\n    2,\n    3\n  ]\n}");
        assert_eq!(render(&value, 1).unwrap(), "{\n \"b\": 1,\n \"a\": [\n  2,\n  3\n ]\n}");
    }

    #[test]
    fn error_carries_line_and_column() {
        let error = serde_json::from_str::<Value>("{\n \"a\": 1,\n}").unwrap_err();
        assert_eq!(error.line(), 3);
        assert!(error.column() >= 1);
        assert_eq!(category(&error), "语法错误");
    }
}
