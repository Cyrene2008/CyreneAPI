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

#[cfg(test)]
mod tests {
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
