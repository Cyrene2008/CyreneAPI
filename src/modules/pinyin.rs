//! 汉字转拼音：`full`（带空格的全拼）、`initials`（声母）、`tone`（带声调）。
//! 字典随 `pinyin` crate 编进二进制，纯本地计算；非汉字原样保留。

use axum::{extract::RawQuery, Json};
use pinyin::{ToPinyin, Pinyin};
use serde::Serialize;

use super::{check_bytes, Params};
use crate::error::ApiError;

/// 一段文字最多 1024 字节：再长就只该走脚本，不该走 HTTP 查询串。
const MAX_TEXT_BYTES: usize = 1024;

#[derive(Serialize)]
pub struct PinyinResponse {
    text: String,
    style: &'static str,
    pinyin: String,
    syllables: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Full,
    Initials,
    Tone,
}

impl Style {
    fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Initials => "initials",
            Self::Tone => "tone",
        }
    }

    /// 单字读音：全拼 / 声母 / 带声调。
    fn render(self, pinyin: Pinyin) -> &'static str {
        match self {
            Self::Full => pinyin.plain(),
            Self::Initials => pinyin.first_letter(),
            Self::Tone => pinyin.with_tone(),
        }
    }
}

/// 把输入拆成「汉字音节」与「原样保留的片段」，再按风格拼接。
/// `initials` 把相邻汉字的声母直接连起来（南岸区 → naq），其余风格用空格分词。
fn transliterate(text: &str, style: Style) -> (String, Vec<String>) {
    let mut syllables: Vec<String> = Vec::new();
    // 每个元素是 (输出片段, 是否来自汉字)
    let mut tokens: Vec<(String, bool)> = Vec::new();
    let mut literal = String::new();

    let flush_literal = |literal: &mut String, tokens: &mut Vec<(String, bool)>| {
        if !literal.is_empty() {
            tokens.push((std::mem::take(literal), false));
        }
    };

    for ch in text.chars() {
        match ch.to_pinyin() {
            Some(pinyin) => {
                flush_literal(&mut literal, &mut tokens);
                syllables.push(pinyin.plain().to_string());
                tokens.push((style.render(pinyin).to_string(), true));
            }
            None => literal.push(ch),
        }
    }
    flush_literal(&mut literal, &mut tokens);

    let mut out = String::new();
    for (index, (token, is_han)) in tokens.iter().enumerate() {
        if index > 0 {
            let previous_han = tokens[index - 1].1;
            // 只有「声母风格 + 前后都是汉字」时才不加空格；原文自带空格的地方也不重复加。
            let separated = !(style == Style::Initials && *is_han && previous_han);
            if separated && !out.ends_with(' ') && !token.starts_with(' ') {
                out.push(' ');
            }
        }
        out.push_str(token);
    }
    (out, syllables)
}

pub async fn get(RawQuery(raw): RawQuery) -> Result<Json<PinyinResponse>, ApiError> {
    let params = Params::new(raw.as_deref());
    let text = params.one("text")?.ok_or(ApiError::BadRequest(
        "缺少 text 参数",
        "试试 /v1/pinyin?text=南岸区&style=full",
    ))?;
    check_bytes(text, MAX_TEXT_BYTES, "text 不能超过 1024 字节")?;
    let style = match params.one("style")?.unwrap_or("full").to_ascii_lowercase().as_str() {
        "full" => Style::Full,
        "initials" => Style::Initials,
        "tone" => Style::Tone,
        _ => {
            return Err(ApiError::BadRequest(
                "style 不支持",
                "style 仅支持 full（全拼）、initials（声母）、tone（带声调）",
            ))
        }
    };
    let (pinyin, syllables) = transliterate(text, style);
    Ok(Json(PinyinResponse { text: text.to_string(), style: style.name(), pinyin, syllables }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_styles_render_expected_shapes() {
        assert_eq!(transliterate("南岸区", Style::Full).0, "nan an qu");
        assert_eq!(transliterate("南岸区", Style::Initials).0, "naq");
        assert_eq!(transliterate("南岸区", Style::Tone).0, "nán àn qū");
        assert_eq!(transliterate("重庆", Style::Full).1, vec!["zhong", "qing"]);
    }

    #[test]
    fn non_han_characters_survive() {
        assert_eq!(transliterate("你好, world", Style::Full).0, "ni hao , world");
        assert_eq!(transliterate("A站", Style::Full).0, "A zhan");
        assert_eq!(transliterate("2026年", Style::Initials).0, "2026 n");
        assert_eq!(transliterate("abc", Style::Full).0, "abc");
        // 原文已有的空格不会被重复补一个。
        assert_eq!(transliterate("Hello 南岸区 2026", Style::Full).0, "Hello nan an qu 2026");
    }
}
