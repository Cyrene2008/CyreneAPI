//! 杂项数据：日期差与随机数。零上游，纯本地计算。
//! `count=1` 返回对象、`count>1` 返回数组，与 /v1/quote 的做法一致。

use axum::{extract::RawQuery, Json};
use chrono::NaiveDate;
use rand::Rng;
use serde::Serialize;
use serde_json::{json, Value};

use super::Params;
use crate::error::ApiError;

#[derive(Serialize)]
pub struct DateDiffResponse {
    from: String,
    to: String,
    unit: &'static str,
    value: i64,
    days: i64,
    same_day: bool,
    weekday_from: String,
    weekday_to: String,
}

fn date(value: &str, key: &'static str) -> Result<NaiveDate, ApiError> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| match key {
        "from" => ApiError::BadRequest("from 日期格式错误", "日期应为 YYYY-MM-DD，如 2026-01-01"),
        _ => ApiError::BadRequest("to 日期格式错误", "日期应为 YYYY-MM-DD，如 2026-10-30"),
    })
}

pub async fn date_diff(RawQuery(raw): RawQuery) -> Result<Json<DateDiffResponse>, ApiError> {
    let params = Params::new(raw.as_deref());
    let from_raw = params.one("from")?.ok_or(ApiError::BadRequest(
        "缺少 from 参数",
        "试试 /v1/misc/date-diff?from=2026-01-01&to=2026-10-30",
    ))?;
    let to_raw = params
        .one("to")?
        .ok_or(ApiError::BadRequest("缺少 to 参数", "试试 /v1/misc/date-diff?from=2026-01-01&to=2026-10-30"))?;
    let from = date(from_raw, "from")?;
    let to = date(to_raw, "to")?;
    let unit = params.one("unit")?.unwrap_or("days").to_ascii_lowercase();
    let days = to.signed_duration_since(from).num_days();
    let value = match unit.as_str() {
        "days" => days,
        // 周与小时都由整天数换算：只看日期，不引入时分秒或夏令时歧义。
        "weeks" => days / 7,
        "hours" => days * 24,
        _ => return Err(ApiError::BadRequest("unit 不支持", "unit 仅支持 days、weeks、hours")),
    };
    Ok(Json(DateDiffResponse {
        from: from.to_string(),
        to: to.to_string(),
        unit: match unit.as_str() {
            "weeks" => "weeks",
            "hours" => "hours",
            _ => "days",
        },
        value,
        days,
        same_day: days == 0,
        weekday_from: from.format("%A").to_string(),
        weekday_to: to.format("%A").to_string(),
    }))
}

fn hex_string(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

fn uuid_v4<R: Rng>(rng: &mut R) -> String {
    let mut bytes = [0u8; 16];
    rand::RngCore::fill_bytes(rng, &mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40; // version 4
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    let hex = hex_string(&bytes);
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

pub async fn random(RawQuery(raw): RawQuery) -> Result<Json<Value>, ApiError> {
    let params = Params::new(raw.as_deref());
    let kind = params.one("type")?.unwrap_or("int").to_ascii_lowercase();
    let count = params.number("count", 1, 1, 20, "count 应为 1–20")?;
    let mut rng = rand::rng();

    let mut items = Vec::with_capacity(count);
    match kind.as_str() {
        "int" => {
            let min = match params.one("min")? {
                Some(value) => value.parse::<i64>().map_err(|_| {
                    ApiError::BadRequest("min 格式错误", "min 应为整数，如 1")
                })?,
                None => 1,
            };
            let max = match params.one("max")? {
                Some(value) => value.parse::<i64>().map_err(|_| {
                    ApiError::BadRequest("max 格式错误", "max 应为整数，如 100")
                })?,
                None => 100,
            };
            if min > max {
                return Err(ApiError::BadRequest("min 不能大于 max", "min 与 max 为闭区间，可相等"));
            }
            for _ in 0..count {
                items.push(json!({"type": "int", "value": rng.random_range(min..=max)}));
            }
        }
        "string" => {
            let length = params.number("length", 16, 1, 128, "length 应为 1–128")?;
            const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
            for _ in 0..count {
                let value: String = (0..length)
                    .map(|_| ALPHABET[rng.random_range(0..ALPHABET.len())] as char)
                    .collect();
                items.push(json!({"type": "string", "value": value}));
            }
        }
        "uuid" => {
            // 手写 v4：填 16 字节随机数后按 RFC 4122 打版本位，不额外引入 uuid 依赖。
            for _ in 0..count {
                items.push(json!({"type": "uuid", "value": uuid_v4(&mut rng)}));
            }
        }
        _ => return Err(ApiError::BadRequest("type 不支持", "type 仅支持 int、string、uuid")),
    }
    // count=1 与 quote 一致返回对象，count>1 返回数组。
    let body = if count == 1 {
        items.pop().ok_or(ApiError::Internal)?
    } else {
        Value::Array(items)
    };
    Ok(Json(body))
}
