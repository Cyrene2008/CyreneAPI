//! 时区换算：同一时刻在两座城市各自的本地表达。
//! `at` 支持 RFC3339 或 Unix 秒，缺省取当前时刻；纯 chrono-tz 本地计算。

use axum::{extract::{RawQuery, State}, Json};
use chrono::{DateTime, Datelike, FixedOffset, Offset, SecondsFormat, TimeZone, Utc};
use chrono_tz::Tz;
use serde::Serialize;
use std::sync::Arc;

use super::{check_bytes, time::parse_instant, Params};
use crate::{error::ApiError, state::AppState};

#[derive(Serialize)]
pub struct Side {
    timezone: String,
    iso: String,
    offset: String,
    utc_offset_seconds: i32,
    weekday: String,
    weekday_zh: String,
    date: String,
    local_time: String,
}

#[derive(Serialize)]
pub struct ConvertResponse {
    timestamp: i64,
    from: Side,
    to: Side,
    same_offset: bool,
}

fn weekday_zh(name: &str) -> &'static str {
    match name {
        "Monday" => "星期一",
        "Tuesday" => "星期二",
        "Wednesday" => "星期三",
        "Thursday" => "星期四",
        "Friday" => "星期五",
        "Saturday" => "星期六",
        _ => "星期日",
    }
}

fn timezone(value: &str, key: &'static str) -> Result<Tz, ApiError> {
    value.parse::<Tz>().map_err(|_| match key {
        "from" => ApiError::BadRequest("from 时区没有认出来", "请使用 IANA 名，如 Asia/Shanghai"),
        _ => ApiError::BadRequest("to 时区没有认出来", "请使用 IANA 名，如 America/New_York"),
    })
}

fn side<Tz2>(moment: DateTime<Tz2>, name: &str) -> Result<Side, ApiError>
where
    Tz2: TimeZone,
    Tz2::Offset: std::fmt::Display,
{
    let fixed: FixedOffset = moment.offset().fix();
    // Unix 秒的范围比 RFC3339 大；先检查当地年份，再进行带偏移的日期格式化。
    moment.naive_utc().checked_add_offset(fixed)
        .filter(|date| (0..=9999).contains(&date.year()))
        .ok_or(ApiError::BadRequest("当地时间超出范围", "换算后的当地年份应在 0000–9999 之间"))?;
    let weekday = moment.format("%A").to_string();
    Ok(Side {
        timezone: name.to_string(),
        iso: moment.to_rfc3339_opts(SecondsFormat::Secs, false),
        offset: format!("{fixed}"),
        utc_offset_seconds: fixed.local_minus_utc(),
        weekday_zh: weekday_zh(&weekday).to_string(),
        weekday,
        date: format!("{:04}-{:02}-{:02}", moment.year(), moment.month(), moment.day()),
        local_time: moment.format("%H:%M:%S").to_string(),
    })
}

pub async fn convert(State(state): State<Arc<AppState>>, RawQuery(raw): RawQuery) -> Result<Json<ConvertResponse>, ApiError> {
    let params = Params::new(raw.as_deref());
    let from_name = params.one("from")?.unwrap_or(&state.config.default_tz);
    let to_name = params.one("to")?.ok_or(ApiError::BadRequest(
        "缺少 to 参数",
        "试试 /v1/time/convert?from=Asia/Shanghai&to=America/New_York",
    ))?;
    let from_zone = timezone(from_name, "from")?;
    let to_zone = timezone(to_name, "to")?;
    let moment = match params.one("at")? {
        Some(value) => parse_instant(value, "at 时间没有认出来")?,
        None => Utc::now(),
    };
    let from = side(moment.with_timezone(&from_zone), from_name)?;
    let to = side(moment.with_timezone(&to_zone), to_name)?;
    Ok(Json(ConvertResponse {
        timestamp: moment.timestamp(),
        same_offset: from.utc_offset_seconds == to.utc_offset_seconds,
        from,
        to,
    }))
}

#[derive(Serialize)]
pub struct ZoneList {
    total: usize,
    offset: usize,
    zones: Vec<&'static str>,
}

pub async fn zones(RawQuery(raw): RawQuery) -> Result<Json<ZoneList>, ApiError> {
    let params = Params::new(raw.as_deref());
    let query = params.one("q")?.unwrap_or("").trim();
    check_bytes(query, 128, "时区关键词最长 128 字节")?;
    let limit = params.number("limit", 20, 1, 100, "limit 应为 1–100")?;
    let offset = params.number("offset", 0, 0, 10_000, "offset 应为 0–10000")?;
    let query = query.to_ascii_lowercase().replace(' ', "_");
    let mut matches: Vec<_> = chrono_tz::TZ_VARIANTS.iter().map(|zone| zone.name())
        .filter(|name| name.to_ascii_lowercase().contains(&query)).collect();
    matches.sort_unstable();
    Ok(Json(ZoneList { total: matches.len(), offset, zones: matches.into_iter().skip(offset).take(limit).collect() }))
}

#[derive(Serialize)]
pub struct WorldClock {
    timestamp: i64,
    clocks: Vec<Side>,
}

pub async fn world_clock(RawQuery(raw): RawQuery) -> Result<Json<WorldClock>, ApiError> {
    let params = Params::new(raw.as_deref());
    let names = params.one("zones")?.ok_or(ApiError::BadRequest(
        "缺少 zones 参数", "请传以逗号分隔的 IANA 时区，如 Asia/Shanghai,Europe/London",
    ))?;
    check_bytes(names, 512, "zones 最长 512 字节，最多 12 个时区")?;
    let moment = match params.one("at")? {
        Some(value) => parse_instant(value, "at 时间没有认出来")?,
        None => Utc::now(),
    };
    let mut clocks = Vec::new();
    for name in names.split(',').map(str::trim) {
        if clocks.len() == 12 {
            return Err(ApiError::BadRequest("时区太多", "一次最多比较 12 个时区"));
        }
        let zone: Tz = name.parse().map_err(|_| ApiError::BadRequest(
            "zones 含有无效时区", "请用 /v1/time/zones 查找 IANA 名，多个时区用逗号分隔",
        ))?;
        clocks.push(side(moment.with_timezone(&zone), name)?);
    }
    Ok(Json(WorldClock { timestamp: moment.timestamp(), clocks }))
}
