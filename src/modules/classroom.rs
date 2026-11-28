//! 教学周按周一换周；随机分组只使用匿名座号。

use std::sync::Arc;

use axum::{
    extract::{RawQuery, State},
    Json,
};
use chrono::{Datelike, NaiveDate, Utc};
use rand::seq::SliceRandom;
use serde::Serialize;

use super::Params;
use crate::{error::ApiError, state::AppState};

#[derive(Serialize)]
pub struct SchoolWeek {
    start: NaiveDate,
    date: NaiveDate,
    timezone: &'static str,
    week: Option<i64>,
    parity: Option<&'static str>,
}

fn parse_date(value: &str, message: &'static str) -> Result<NaiveDate, ApiError> {
    let hint = "日期应为 YYYY-MM-DD，如 2026-09-02";
    // chrono 也能读非补零和带符号的年份；对外只接受四位年、两位月和日。
    if value.len() != 10 {
        return Err(ApiError::BadRequest(message, hint));
    }
    value
        .parse::<NaiveDate>()
        .ok()
        .filter(|date| date.to_string() == value)
        .ok_or(ApiError::BadRequest(message, hint))
}

pub async fn school_week(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Result<Json<SchoolWeek>, ApiError> {
    let params = Params::new(raw.as_deref());
    let start = params.one("start")?.ok_or(ApiError::BadRequest(
        "缺少 start 参数",
        "start 应为学期第一周内的任意日期，如 2026-09-02",
    ))?;
    let start = parse_date(start, "start 日期格式错误")?;
    let tz = match params.one("tz")? {
        Some(zone) => zone.parse().map_err(|_| {
            ApiError::BadRequest("时区没有认出来", "请使用 IANA 名，如 Asia/Shanghai")
        })?,
        None => state.timezone,
    };
    let date = match params.one("date")? {
        Some(value) => parse_date(value, "date 日期格式错误")?,
        None => Utc::now().with_timezone(&tz).date_naive(),
    };
    // start 在周中时，该周周一已经是第一周；只比较本地日期，不受夏令时影响。
    let elapsed = (date - start).num_days() + i64::from(start.weekday().num_days_from_monday());
    let week = (elapsed >= 0).then_some(elapsed / 7 + 1);
    let parity = week.map(|n| if n % 2 == 1 { "odd" } else { "even" });
    Ok(Json(SchoolWeek {
        start,
        date,
        timezone: tz.name(),
        week,
        parity,
    }))
}

#[derive(Serialize)]
pub struct Groups {
    size: usize,
    group_count: usize,
    groups: Vec<Vec<usize>>,
}

fn required_count(
    params: &Params,
    key: &str,
    max: usize,
    hint: &'static str,
) -> Result<usize, ApiError> {
    let value = params
        .one(key)?
        .ok_or(ApiError::BadRequest("缺少必填参数", hint))?;
    value
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=max).contains(n))
        .ok_or(ApiError::BadRequest("参数数值越界或格式错误", hint))
}

pub async fn groups(RawQuery(raw): RawQuery) -> Result<Json<Groups>, ApiError> {
    let params = Params::new(raw.as_deref());
    let size = required_count(&params, "size", 200, "size 应为 1–200 之间的整数")?;
    let group_count = required_count(&params, "groups", size, "groups 应为 1 到 size 之间的整数")?;
    let mut seats: Vec<_> = (1..=size).collect();
    seats.shuffle(&mut rand::rng());
    let mut groups = vec![Vec::new(); group_count];
    for (i, seat) in seats.into_iter().enumerate() {
        groups[i % group_count].push(seat);
    }
    Ok(Json(Groups {
        size,
        group_count,
        groups,
    }))
}
