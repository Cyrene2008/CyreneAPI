use std::sync::Arc;

use axum::{extract::{RawQuery, State}, Json};
use chrono::{DateTime, Datelike, Offset, SecondsFormat, Utc, Weekday};
use serde::Serialize;

use crate::{error::ApiError, state::AppState};
use super::{enabled, Params};

#[derive(Serialize)]
pub struct TimeResponse {
    timestamp: i64,
    timestamp_ms: i64,
    iso: String,
    timezone: String,
    utc_offset_seconds: i32,
    week: u32,
    day_of_year: u32,
    is_weekend: bool,
}

pub async fn get(State(state): State<Arc<AppState>>, RawQuery(raw): RawQuery) -> Result<Json<TimeResponse>, ApiError> {
    enabled(&state, "time")?;
    let params = Params::new(raw.as_deref());
    let timezone = params.one("tz")?.unwrap_or(&state.config.default_tz);
    let tz: chrono_tz::Tz = timezone.parse()
        .map_err(|_| ApiError::BadRequest("时区没有认出来", "请使用 IANA 名，如 Asia/Shanghai"))?;
    let now = Utc::now().with_timezone(&tz);
    Ok(Json(TimeResponse {
        timestamp: now.timestamp(), timestamp_ms: now.timestamp_millis(),
        iso: now.to_rfc3339_opts(SecondsFormat::Millis, false), timezone: timezone.to_string(),
        utc_offset_seconds: now.offset().fix().local_minus_utc(),
        week: now.iso_week().week(), day_of_year: now.ordinal(),
        is_weekend: matches!(now.weekday(), Weekday::Sat | Weekday::Sun),
    }))
}

/// 时区换算和倒计时都使用绝对时刻；没有 UTC 偏移的本地时间可能有歧义。
pub(super) fn parse_instant(value: &str, message: &'static str) -> Result<DateTime<Utc>, ApiError> {
    let instant = match value.parse::<i64>() {
        Ok(seconds) => DateTime::from_timestamp(seconds, 0),
        Err(_) => DateTime::parse_from_rfc3339(value).ok().map(|t| t.to_utc()),
    };
    instant.ok_or(ApiError::BadRequest(message, "请传 Unix 整秒或带时区偏移的 RFC3339 时间，如 2026-09-01T08:00:00Z"))
}

#[derive(Serialize)]
pub struct Countdown {
    at_ms: i64,
    target_ms: i64,
    delta_ms: i64,
    status: &'static str,
    days: u64,
    hours: u64,
    minutes: u64,
    seconds: u64,
    milliseconds: u64,
}

pub async fn countdown(RawQuery(raw): RawQuery) -> Result<Json<Countdown>, ApiError> {
    let params = Params::new(raw.as_deref());
    let target = params.one("target")?.ok_or(ApiError::BadRequest(
        "缺少 target 参数", "试试 /v1/time/countdown?target=2026-09-01T08:00:00Z",
    ))?;
    let target_ms = parse_instant(target, "target 时间没有认出来")?.timestamp_millis();
    let at_ms = match params.one("at")? {
        Some(value) => parse_instant(value, "at 时间没有认出来")?,
        None => Utc::now(),
    }.timestamp_millis();
    let delta_ms = target_ms - at_ms;
    let ms = delta_ms.unsigned_abs();
    let status = match delta_ms.cmp(&0) {
        std::cmp::Ordering::Greater => "future",
        std::cmp::Ordering::Equal => "now",
        std::cmp::Ordering::Less => "past",
    };
    Ok(Json(Countdown {
        at_ms, target_ms, delta_ms, status,
        days: ms / 86_400_000, hours: ms / 3_600_000 % 24, minutes: ms / 60_000 % 60,
        seconds: ms / 1_000 % 60, milliseconds: ms % 1_000,
    }))
}
