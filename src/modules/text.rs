//! 文本工具：Base64 编解码与 MD5/SHA-1/SHA-256 摘要。
//! 全部为纯本地计算，零上游、零第三方服务；输出固定为小写十六进制 / 标准 Base64。

use axum::{extract::RawQuery, Json};
use base64::{
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
    Engine,
};
use serde::Serialize;
use sha2::Digest;

use super::{check_bytes, Params};
use crate::error::ApiError;

/// 文本工具统一上限：避免一次请求把 CPU 和响应体拖爆。
const MAX_TEXT_BYTES: usize = 8192;

#[derive(Serialize)]
pub struct Base64Response {
    mode: &'static str,
    input_bytes: usize,
    output_bytes: usize,
    text: String,
}

#[derive(Serialize)]
pub struct HashResponse {
    algo: &'static str,
    hex: String,
    input_bytes: usize,
}

fn to_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

/// 标准 Base64 输出；解码时顺带接受无填充与 URL-safe 两种常见变体。
fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let trimmed = input.trim();
    [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD]
        .into_iter()
        .find_map(|engine| engine.decode(trimmed).ok())
}

pub async fn base64(RawQuery(raw): RawQuery) -> Result<Json<Base64Response>, ApiError> {
    let params = Params::new(raw.as_deref());
    let text = params
        .one("text")?
        .ok_or(ApiError::BadRequest("缺少 text 参数", "试试 /v1/text/base64?mode=encode&text=hello"))?;
    check_bytes(text, MAX_TEXT_BYTES, "text 不能超过 8192 字节")?;
    let mode = params.one("mode")?.unwrap_or("encode").to_ascii_lowercase();

    let response = match mode.as_str() {
        "encode" => {
            let encoded = STANDARD.encode(text.as_bytes());
            Base64Response {
                mode: "encode",
                input_bytes: text.len(),
                output_bytes: encoded.len(),
                text: encoded,
            }
        }
        "decode" => {
            let bytes = decode_base64(text).ok_or(ApiError::BadRequest(
                "Base64 解码失败",
                "请输入标准 Base64；非法字符或长度不合法都会失败",
            ))?;
            let decoded = String::from_utf8(bytes).map_err(|_| {
                ApiError::BadRequest("解码结果不是 UTF-8 文本", "二进制内容请改用其他工具处理")
            })?;
            Base64Response {
                mode: "decode",
                input_bytes: text.len(),
                output_bytes: decoded.len(),
                text: decoded,
            }
        }
        _ => return Err(ApiError::BadRequest("mode 不支持", "mode 仅支持 encode 或 decode")),
    };
    Ok(Json(response))
}

pub async fn hash(RawQuery(raw): RawQuery) -> Result<Json<HashResponse>, ApiError> {
    let params = Params::new(raw.as_deref());
    let text = params
        .one("text")?
        .ok_or(ApiError::BadRequest("缺少 text 参数", "试试 /v1/text/hash?algo=sha256&text=abc"))?;
    check_bytes(text, MAX_TEXT_BYTES, "text 不能超过 8192 字节")?;
    // 缺省 sha256；算法名大小写不敏感。
    let algo = params.one("algo")?.unwrap_or("sha256").to_ascii_lowercase();
    let digest = match algo.as_str() {
        "md5" => md5::Md5::digest(text.as_bytes()).to_vec(),
        "sha1" => sha1::Sha1::digest(text.as_bytes()).to_vec(),
        "sha256" => sha2::Sha256::digest(text.as_bytes()).to_vec(),
        _ => return Err(ApiError::BadRequest("algo 不支持", "algo 仅支持 md5、sha1、sha256")),
    };
    let algo = match algo.as_str() {
        "md5" => "md5",
        "sha1" => "sha1",
        _ => "sha256",
    };
    Ok(Json(HashResponse { algo, hex: to_hex(&digest), input_bytes: text.len() }))
}

/// 汉字是否落在 CJK 统一表意文字（含扩展 A / 兼容区）。
fn is_hanzi(ch: char) -> bool {
    matches!(ch as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F)
}

#[derive(Serialize)]
pub struct CountResponse {
    chars: usize,
    chars_no_space: usize,
    hanzi: usize,
    letters: usize,
    digits: usize,
    words: usize,
    reading_seconds: u64,
    reading_minutes: f64,
}

/// 字数统计：汉字按字算，英文/数字按连续串算一个词。
/// 阅读时长按中文 300 字/分钟、英文 200 词/分钟估算，四舍五入到秒。
fn count_text(text: &str) -> CountResponse {
    let mut chars = 0usize;
    let mut chars_no_space = 0usize;
    let mut hanzi = 0usize;
    let mut letters = 0usize;
    let mut digits = 0usize;
    let mut english_words = 0usize;
    let mut in_word = false;

    let finish_word = |in_word: &mut bool, english_words: &mut usize| {
        if *in_word {
            *english_words += 1;
            *in_word = false;
        }
    };

    for ch in text.chars() {
        chars += 1;
        if !ch.is_whitespace() {
            chars_no_space += 1;
        }
        if is_hanzi(ch) {
            finish_word(&mut in_word, &mut english_words);
            hanzi += 1;
        } else if ch.is_ascii_alphabetic() {
            letters += 1;
            in_word = true;
        } else if ch.is_ascii_digit() {
            digits += 1;
            in_word = true;
        } else {
            finish_word(&mut in_word, &mut english_words);
        }
    }
    finish_word(&mut in_word, &mut english_words);

    let words = english_words + hanzi;
    let seconds = hanzi as f64 / 5.0 + english_words as f64 * 0.3;
    let reading_seconds = if chars == 0 { 0 } else { (seconds.ceil() as u64).max(1) };
    let reading_minutes = (reading_seconds as f64 / 60.0 * 100.0).round() / 100.0;
    CountResponse {
        chars,
        chars_no_space,
        hanzi,
        letters,
        digits,
        words,
        reading_seconds,
        reading_minutes,
    }
}

pub async fn count(RawQuery(raw): RawQuery) -> Result<Json<CountResponse>, ApiError> {
    let params = Params::new(raw.as_deref());
    let text = params.one("text")?.ok_or(ApiError::BadRequest(
        "缺少 text 参数",
        "试试 /v1/text/count?text=南岸区 hello 2026",
    ))?;
    check_bytes(text, MAX_TEXT_BYTES, "text 不能超过 8192 字节")?;
    Ok(Json(count_text(text)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_separates_hanzi_letters_and_digits() {
        let counted = count_text("南岸区 hello 2026");
        assert_eq!(counted.chars, 14);
        assert_eq!(counted.chars_no_space, 12);
        assert_eq!(counted.hanzi, 3);
        assert_eq!(counted.letters, 5);
        assert_eq!(counted.digits, 4);
        assert_eq!(counted.words, 5, "3 个汉字 + hello + 2026");
        assert!(counted.reading_seconds >= 1);
    }

    #[test]
    fn empty_text_reads_zero() {
        let counted = count_text("");
        assert_eq!(counted.chars, 0);
        assert_eq!(counted.words, 0);
        assert_eq!(counted.reading_seconds, 0);
        assert_eq!(counted.reading_minutes, 0.0);
    }

    #[test]
    fn punctuation_and_newlines_do_not_become_words() {
        let counted = count_text("a,b\nc");
        assert_eq!(counted.letters, 3);
        assert_eq!(counted.words, 3);
        assert_eq!(counted.chars_no_space, 4);
    }

    #[test]
    fn hex_lowercase_and_known_vectors() {
        assert_eq!(to_hex(&[0x00, 0x0f, 0xab, 0xff]), "000fabff");
        assert_eq!(
            to_hex(&sha2::Sha256::digest(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(to_hex(&md5::Md5::digest(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(to_hex(&sha1::Sha1::digest(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn decode_accepts_padding_and_url_safe_variants() {
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(decode_base64("aGVsbG8").unwrap(), b"hello");
        assert_eq!(decode_base64("5L2g5aW9").unwrap(), "你好".as_bytes());
        assert!(decode_base64("not base64!!").is_none());
    }
}
