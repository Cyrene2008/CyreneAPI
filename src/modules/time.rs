use std::sync::Arc;

use axum::{extract::{RawQuery, State}, Json};
use chrono::{Datelike, Offset, SecondsFormat, Utc, Weekday};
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
