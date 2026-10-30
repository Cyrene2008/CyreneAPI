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

#[cfg(test)]
mod tests {
    use super::*;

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
