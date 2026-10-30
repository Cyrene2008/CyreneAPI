//! 时区换算：同一时刻在两座城市各自的本地表达。
//! `at` 支持 RFC3339 或 Unix 秒，缺省取当前时刻；纯 chrono-tz 本地计算。

use axum::{extract::{RawQuery, State}, Json};
use chrono::{DateTime, Datelike, FixedOffset, Offset, SecondsFormat, TimeZone, Utc};
use chrono_tz::Tz;
use serde::Serialize;
use std::sync::Arc;

use super::Params;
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

fn parse_at(value: &str) -> Result<DateTime<Utc>, ApiError> {
    if let Ok(seconds) = value.parse::<i64>() {
        return DateTime::from_timestamp(seconds, 0).ok_or_else(|| {
            ApiError::BadRequest("at 时间戳越界", "请传 RFC3339 或合理的 Unix 秒")
        });
    }
    DateTime::parse_from_rfc3339(value)
        .map(|moment| moment.with_timezone(&Utc))
        .map_err(|_| ApiError::BadRequest("at 时间没有认出来", "请传 RFC3339 或 Unix 秒，如 2026-10-30T12:00:00+08:00"))
}

fn side<Tz2>(moment: DateTime<Tz2>, name: &str) -> Side
where
    Tz2: TimeZone,
    Tz2::Offset: std::fmt::Display,
{
    let fixed: FixedOffset = moment.offset().fix();
    let weekday = moment.format("%A").to_string();
    Side {
        timezone: name.to_string(),
        iso: moment.to_rfc3339_opts(SecondsFormat::Secs, false),
        offset: format!("{fixed}"),
        utc_offset_seconds: fixed.local_minus_utc(),
        weekday_zh: weekday_zh(&weekday).to_string(),
        weekday,
        date: format!("{:04}-{:02}-{:02}", moment.year(), moment.month(), moment.day()),
        local_time: moment.format("%H:%M:%S").to_string(),
    }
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
        Some(value) => parse_at(value)?,
        None => Utc::now(),
    };
    let from = side(moment.with_timezone(&from_zone), from_name);
    let to = side(moment.with_timezone(&to_zone), to_name);
    Ok(Json(ConvertResponse {
        timestamp: moment.timestamp(),
        same_offset: from.utc_offset_seconds == to.utc_offset_seconds,
        from,
        to,
    }))
}
