//! 农历黄历：农历日期、干支、生肖、节气与宜忌。
//! 全部由 `lunar-rs`（寿星天文历算法）在本地算，零上游、零第三方服务；
//! 一天之内结果不变，所以整份响应按 `public, max-age=3600` 缓存。

use std::sync::Arc;

use axum::{
    extract::{RawQuery, State},
    http::{header, HeaderValue},
    response::{IntoResponse, Response},
    Json,
};
use chrono::{Datelike, NaiveDate, Utc};
use lunar_rs::{Lunar, Solar};
use serde::Serialize;

use super::{enabled, Params};
use crate::error::ApiError;
use crate::state::AppState;

/// 算法来源，响应里要写明用的是哪套，方便核对结果。
const SOURCE: &str = "lunar-rs";
/// 寿星天文历覆盖范围远大于此；收窄到 1900–2100，避免把「〇年」这类早期年份端上桌。
const MIN_YEAR: i32 = 1900;
const MAX_YEAR: i32 = 2100;
/// 节气间隔约 15 天，最多回看 16 天一定能落在某个节气当天上。
const TERM_LOOKBACK_DAYS: i64 = 16;

#[derive(Serialize)]
pub struct AlmanacResponse {
    date: String,
    lunar: LunarDate,
    zodiac: String,
    ganzhi: GanZhi,
    solar_term: Option<String>,
    jieqi_today: bool,
    festivals: Vec<String>,
    yi: Vec<String>,
    ji: Vec<String>,
    weekday_zh: String,
    timezone: String,
    source: &'static str,
}

#[derive(Serialize)]
pub struct LunarDate {
    year: String,
    month: String,
    day: String,
    text: String,
}

#[derive(Serialize)]
pub struct GanZhi {
    year: String,
    month: String,
    day: String,
}

/// 严格解析 `YYYY-MM-DD`：`NaiveDate` 会接受非补零写法，这里再回写比对一次。
fn parse_date(value: &str) -> Result<NaiveDate, ApiError> {
    let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| {
        ApiError::BadRequest("date 日期格式错误", "日期应为 YYYY-MM-DD，如 2026-10-30")
    })?;
    if date.format("%Y-%m-%d").to_string() != value {
        return Err(ApiError::BadRequest(
            "date 日期格式错误",
            "日期应为 YYYY-MM-DD，如 2026-10-30",
        ));
    }
    if !(MIN_YEAR..=MAX_YEAR).contains(&date.year()) {
        return Err(ApiError::Invalid(
            format!("date 超出范围：只支持 {MIN_YEAR}-01-01 到 {MAX_YEAR}-12-31"),
            "农历表只覆盖 1900–2100，请换一个日期",
        ));
    }
    Ok(date)
}

/// 阳历日期 → 寿星天文历的 Solar；年份已在 `parse_date` 里收窄，正常不会失败。
fn solar_of(date: NaiveDate) -> Result<Solar, ApiError> {
    Solar::from_ymd(date.year(), date.month() as i32, date.day() as i32)
        .map_err(|_| ApiError::Invalid(format!("{date} 超出农历可算范围"), "请换一个更近的日期"))
}

/// 当前所在的节气：`jie_qi()` 只在节气当天有名字，所以从今天往回找最近的节气日。
/// 返回节气名与「今天是不是节气当天」。
fn current_term(date: NaiveDate) -> Option<(String, bool)> {
    for offset in 0..=TERM_LOOKBACK_DAYS {
        let day = date - chrono::Duration::days(offset);
        let solar = solar_of(day).ok()?;
        let name = solar.lunar().jie_qi();
        if !name.is_empty() {
            return Some((name.to_string(), offset == 0));
        }
    }
    None
}

/// 阳历节日 + 农历节日 + 两边的「其他节日」，按出现顺序去重。
fn festivals(solar: &Solar, lunar: &Lunar) -> Vec<String> {
    let mut merged: Vec<String> = Vec::new();
    let names = solar
        .festivals()
        .into_iter()
        .chain(solar.other_festivals())
        .chain(lunar.festivals())
        .chain(lunar.other_festivals());
    for name in names {
        if !name.is_empty() && !merged.iter().any(|seen| seen == name) {
            merged.push(name.to_string());
        }
    }
    merged
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Result<Response, ApiError> {
    enabled(&state, "almanac")?;
    let params = Params::new(raw.as_deref());
    let timezone = params.one("tz")?.unwrap_or(&state.config.default_tz);
    let tz: chrono_tz::Tz = timezone
        .parse()
        .map_err(|_| ApiError::BadRequest("时区没有认出来", "请使用 IANA 名，如 Asia/Shanghai"))?;
    // date 缺省 = 配置时区的今天；tz 只影响这个缺省值，不改变农历本身（农历是中国时区的历法）。
    let date = match params.one("date")? {
        Some(value) => parse_date(value)?,
        None => Utc::now().with_timezone(&tz).date_naive(),
    };
    if !(MIN_YEAR..=MAX_YEAR).contains(&date.year()) {
        return Err(ApiError::Invalid(
            format!("date 超出范围：只支持 {MIN_YEAR}-01-01 到 {MAX_YEAR}-12-31"),
            "农历表只覆盖 1900–2100，请换一个日期",
        ));
    }

    let solar = solar_of(date)?;
    let lunar = solar.clone().lunar();
    let (solar_term, jieqi_today) = match current_term(date) {
        Some((name, today)) => (Some(name), today),
        None => (None, false),
    };

    // `month_in_chinese` 对闰月已经带了「月」字（闰四月），别再加一个。
    let month_name = lunar.month_in_chinese();
    let month_text = if month_name.ends_with('月') { month_name } else { format!("{month_name}月") };
    let day_text = lunar.day_in_chinese();
    let year_gz = lunar.year_in_gan_zhi();
    let body = AlmanacResponse {
        date: date.format("%Y-%m-%d").to_string(),
        lunar: LunarDate {
            year: year_gz.clone(),
            month: month_text.clone(),
            day: day_text.to_string(),
            text: format!("{year_gz}年{month_text}{day_text}"),
        },
        zodiac: lunar.year_sheng_xiao().to_string(),
        ganzhi: GanZhi {
            year: year_gz,
            month: lunar.month_in_gan_zhi(),
            day: lunar.day_in_gan_zhi(),
        },
        solar_term,
        jieqi_today,
        festivals: festivals(&solar, &lunar),
        // 宜忌由寿星天文历的建除/神煞表算出，能算就给真的；算不出时保持空数组，绝不编。
        yi: lunar.day_yi().into_iter().map(str::to_string).collect(),
        ji: lunar.day_ji().into_iter().map(str::to_string).collect(),
        weekday_zh: format!("星期{}", solar.week_in_chinese()),
        timezone: timezone.to_string(),
        source: SOURCE,
    };
    let mut response = Json(body).into_response();
    // 宜忌一天不变，允许中间层共享缓存一小时。
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
    Ok(response)
}
