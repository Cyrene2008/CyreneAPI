//! 公历月视图、工作日和日期进度。工作日只按周一至周五计算，不推断法定假日或调休。

use std::sync::{Arc, OnceLock};

use axum::{
    extract::{RawQuery, State},
    http::header,
    response::IntoResponse,
    Json,
};
use chrono::{Datelike, Duration, NaiveDate, Utc, Weekday};
use chrono_tz::Tz;
use lunar_rs::JieQi;
use serde::Serialize;

use super::Params;
use crate::{error::ApiError, state::AppState};

const FIRST_YEAR: i32 = 1900;
const LAST_YEAR: i32 = 2100;
const MAX_OFFSET: i64 = 36_500;

fn required<'p>(params: &'p Params, key: &str, hint: &'static str) -> Result<&'p str, ApiError> {
    params
        .one(key)?
        .ok_or(ApiError::BadRequest("缺少必填参数", hint))
}

fn date(value: &str) -> Result<NaiveDate, ApiError> {
    let err = ApiError::BadRequest(
        "日期格式或范围错误",
        "请传 0001–9999 年间的有效日期，如 2024-02-29",
    );
    if value.len() != 10 {
        return Err(err);
    }
    value
        .parse::<NaiveDate>()
        .ok()
        .filter(|d| (1..=9999).contains(&d.year()) && d.to_string() == value)
        .ok_or(err)
}

fn timezone(params: &Params, state: &AppState) -> Result<Tz, ApiError> {
    match params.one("tz")? {
        None => Ok(state.timezone),
        Some(name) => name.parse().map_err(|_| {
            ApiError::BadRequest("时区没有认出来", "请使用 IANA 名，如 Asia/Shanghai")
        }),
    }
}

fn weekend(d: NaiveDate) -> bool {
    matches!(d.weekday(), Weekday::Sat | Weekday::Sun)
}

#[derive(Serialize)]
pub struct GridDay {
    date: NaiveDate,
    weekday: u32,
    is_weekend: bool,
    in_month: bool,
}

#[derive(Serialize)]
pub struct GridWeek {
    iso_year: i32,
    iso_week: u32,
    days: [GridDay; 7],
}

#[derive(Serialize)]
pub struct Month {
    month: String,
    timezone: &'static str,
    day_count: u32,
    weeks: Vec<GridWeek>,
}

fn month_grid(first: NaiveDate, tz: Tz) -> Month {
    let day_count = u32::from(first.num_days_in_month());
    let end = first + Duration::days(i64::from(day_count) - 1);
    let mut monday = first.week(Weekday::Mon).first_day();
    let mut weeks = Vec::with_capacity(6);
    while monday <= end {
        let iso = monday.iso_week();
        weeks.push(GridWeek {
            iso_year: iso.year(),
            iso_week: iso.week(),
            days: std::array::from_fn(|i| {
                let date = monday + Duration::days(i as i64);
                GridDay {
                    date,
                    weekday: date.weekday().number_from_monday(),
                    is_weekend: weekend(date),
                    in_month: date.month() == first.month(),
                }
            }),
        });
        monday += Duration::weeks(1);
    }
    Month {
        month: first.format("%Y-%m").to_string(),
        timezone: tz.name(),
        day_count,
        weeks,
    }
}

pub async fn month(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Month>, ApiError> {
    let params = Params::new(raw.as_deref());
    let tz = timezone(&params, &state)?;
    let err = ApiError::BadRequest(
        "月份格式或范围错误",
        "请传 1900-01 至 2100-12 的月份，如 2024-02",
    );
    let first = match params.one("month")? {
        Some(value) if value.len() == 7 => date(&format!("{value}-01")).map_err(|_| {
            ApiError::BadRequest("月份格式或范围错误", "月份格式应为 YYYY-MM，如 2024-02")
        })?,
        Some(_) => return Err(err),
        None => Utc::now()
            .with_timezone(&tz)
            .date_naive()
            .with_day(1)
            .ok_or(ApiError::Internal)?,
    };
    if !(FIRST_YEAR..=LAST_YEAR).contains(&first.year()) {
        return Err(err);
    }
    Ok(Json(month_grid(first, tz)))
}

#[derive(Serialize)]
pub struct Workdays {
    from: NaiveDate,
    to: NaiveDate,
    days: i64,
    workdays: i64,
    weekend_days: i64,
}

fn count_workdays(from: NaiveDate, to: NaiveDate) -> Result<Workdays, ApiError> {
    if to < from {
        return Err(ApiError::BadRequest(
            "结束日期早于开始日期",
            "请确保 from 不晚于 to；首尾均计入",
        ));
    }
    let days = (to - from).num_days() + 1;
    let start = i64::from(from.weekday().num_days_from_monday());
    let tail = (0..days % 7)
        .filter(|offset| (start + offset) % 7 < 5)
        .count() as i64;
    let workdays = days / 7 * 5 + tail;
    Ok(Workdays {
        from,
        to,
        days,
        workdays,
        weekend_days: days - workdays,
    })
}

pub async fn workdays(RawQuery(raw): RawQuery) -> Result<Json<Workdays>, ApiError> {
    let params = Params::new(raw.as_deref());
    let from = date(required(
        &params,
        "from",
        "请用 from 指定开始日期，如 2024-02-29",
    )?)?;
    let to = date(required(
        &params,
        "to",
        "请用 to 指定结束日期，如 2024-03-04",
    )?)?;
    count_workdays(from, to).map(Json)
}

#[derive(Serialize)]
pub struct Offset {
    date: NaiveDate,
    amount: i64,
    unit: &'static str,
    result: NaiveDate,
    weekday: u32,
}

/// 从工作日起连续五步总是同一星期几；周末起步先消耗一步抵达首个工作日。
fn shift_weekdays(mut day: NaiveDate, amount: i64) -> NaiveDate {
    let mut left = amount.abs();
    let step = Duration::days(amount.signum());
    if left > 0 && weekend(day) {
        while weekend(day) {
            day += step;
        }
        left -= 1;
    }
    day += Duration::weeks(left / 5 * amount.signum());
    for _ in 0..left % 5 {
        day += step;
        while weekend(day) {
            day += step;
        }
    }
    day
}

pub async fn offset(RawQuery(raw): RawQuery) -> Result<Json<Offset>, ApiError> {
    let params = Params::new(raw.as_deref());
    let start = date(required(
        &params,
        "date",
        "请用 date 指定起算日期，如 2024-03-01",
    )?)?;
    let amount = required(&params, "amount", "请用 amount 指定偏移天数，如 -3")?
        .parse::<i64>()
        .ok()
        .filter(|v| (-MAX_OFFSET..=MAX_OFFSET).contains(v))
        .ok_or(ApiError::BadRequest(
            "偏移天数无效",
            "amount 应为 -36500 至 36500 之间的整数",
        ))?;
    let (unit, result) = match params.one("unit")? {
        None | Some("days") => ("days", start + Duration::days(amount)),
        Some("weekdays") => ("weekdays", shift_weekdays(start, amount)),
        _ => {
            return Err(ApiError::BadRequest(
                "偏移单位无效",
                "unit 仅支持 days（自然日）和 weekdays（周一至周五）",
            ))
        }
    };
    if !(1..=9999).contains(&result.year()) {
        return Err(ApiError::BadRequest(
            "偏移结果超出日期范围",
            "结果必须介于 0001-01-01 与 9999-12-31 之间",
        ));
    }
    Ok(Json(Offset {
        date: start,
        amount,
        unit,
        result,
        weekday: result.weekday().number_from_monday(),
    }))
}

#[derive(Serialize)]
pub struct SolarTerm {
    name: String,
    date: String,
}

#[derive(Serialize)]
pub struct SolarTerms {
    year: i32,
    timezone: &'static str,
    source: &'static str,
    terms: Vec<SolarTerm>,
}

static SOLAR_YEARS: [OnceLock<SolarTerms>; (LAST_YEAR - FIRST_YEAR + 1) as usize] =
    [const { OnceLock::new() }; (LAST_YEAR - FIRST_YEAR + 1) as usize];

fn terms_for(year: i32) -> SolarTerms {
    // lunar-rs 序号 0 是上一公历年的冬至；1..=24 恰好从本年小寒到本年冬至。
    let terms = (1..=24)
        .map(|i| {
            let term = JieQi::from_index(year, i);
            SolarTerm {
                name: term.name().into(),
                date: term.solar().to_ymd(),
            }
        })
        .collect();
    SolarTerms {
        year,
        timezone: "UTC+08:00",
        source: "lunar-rs",
        terms,
    }
}

pub async fn solar_terms(RawQuery(raw): RawQuery) -> Result<impl IntoResponse, ApiError> {
    let params = Params::new(raw.as_deref());
    let year = required(&params, "year", "请用 year 指定公历年，如 2024")?
        .parse::<i32>()
        .ok()
        .filter(|y| (FIRST_YEAR..=LAST_YEAR).contains(y))
        .ok_or(ApiError::BadRequest(
            "节气年份无效",
            "year 应为 1900 至 2100 之间的整数",
        ))?;
    let slot = &SOLAR_YEARS[(year - FIRST_YEAR) as usize];
    let body = match slot.get() {
        Some(body) => body,
        None => tokio::task::spawn_blocking(move || slot.get_or_init(|| terms_for(year)))
            .await
            .map_err(|_| ApiError::Internal)?,
    };
    Ok((
        [(header::CACHE_CONTROL, "public, max-age=86400")],
        Json(body),
    ))
}

#[derive(Serialize)]
pub struct Period {
    day: u32,
    total: u32,
    remaining: u32,
}

impl Period {
    fn new(day: u32, total: u32) -> Self {
        Self {
            day,
            total,
            remaining: total - day,
        }
    }
}

#[derive(Serialize)]
pub struct Progress {
    date: NaiveDate,
    timezone: &'static str,
    week: Period,
    month: Period,
    year: Period,
}

fn progress_on(date: NaiveDate, tz: Tz) -> Progress {
    Progress {
        date,
        timezone: tz.name(),
        week: Period::new(date.weekday().number_from_monday(), 7),
        month: Period::new(date.day(), u32::from(date.num_days_in_month())),
        year: Period::new(date.ordinal(), 365 + u32::from(date.leap_year())),
    }
}

pub async fn progress(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Progress>, ApiError> {
    let params = Params::new(raw.as_deref());
    let tz = timezone(&params, &state)?;
    let selected = match params.one("date")? {
        Some(value) => date(value)?,
        None => Utc::now().with_timezone(&tz).date_naive(),
    };
    Ok(Json(progress_on(selected, tz)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_includes_iso_week_year_and_only_needed_rows() {
        let jan = month_grid(date("2021-01-01").unwrap(), chrono_tz::UTC);
        let first = &jan.weeks[0];
        assert_eq!((first.iso_year, first.iso_week), (2020, 53));
        assert_eq!(first.days[0].date, date("2020-12-28").unwrap());
        assert!(!first.days[0].in_month && first.days[4].in_month);
        assert!(first.days[5].is_weekend && first.days[6].is_weekend);
        for (first, rows) in [("2021-02-01", 4), ("2024-02-01", 5), ("2025-03-01", 6)] {
            let m = month_grid(date(first).unwrap(), chrono_tz::UTC);
            assert_eq!(m.weeks.len(), rows);
            assert_eq!(
                m.weeks
                    .iter()
                    .flat_map(|w| &w.days)
                    .filter(|d| d.in_month)
                    .count(),
                m.day_count as usize
            );
        }
    }

    #[test]
    fn weekdays_match_day_by_day_in_both_directions_and_include_both_ends() {
        let monday = date("2024-02-26").unwrap();
        for start_day in 0..7 {
            let start = monday + Duration::days(start_day);
            for n in -18_i64..=18 {
                let mut expected = start;
                for _ in 0..n.abs() {
                    loop {
                        expected += Duration::days(n.signum());
                        if !weekend(expected) {
                            break;
                        }
                    }
                }
                assert_eq!(shift_weekdays(start, n), expected);
            }
            for length in 0..23 {
                let end = start + Duration::days(length);
                let response = count_workdays(start, end).unwrap();
                let expected = (0..=length)
                    .filter(|d| !weekend(start + Duration::days(*d)))
                    .count() as i64;
                assert_eq!(
                    (response.days, response.workdays, response.weekend_days),
                    (length + 1, expected, length + 1 - expected)
                );
            }
        }
        assert!(count_workdays(monday, monday - Duration::days(1)).is_err());
    }

    #[test]
    fn progress_observes_gregorian_leap_years_and_day_end() {
        let leap = progress_on(date("2000-02-29").unwrap(), chrono_tz::UTC);
        assert_eq!(
            (leap.month.day, leap.month.total, leap.month.remaining),
            (29, 29, 0)
        );
        assert_eq!((leap.year.day, leap.year.total), (60, 366));
        let common = progress_on(date("1900-12-31").unwrap(), chrono_tz::UTC);
        assert_eq!((common.year.total, common.year.remaining), (365, 0));
        assert!(
            date("1900-02-29").is_err()
                && date("2020-2-09").is_err()
                && date("0000-01-01").is_err()
        );
    }

    #[test]
    fn solar_terms_cover_the_gregorian_year_and_known_chinese_dates() {
        for year in [FIRST_YEAR, 2024, 2025, LAST_YEAR] {
            let table = terms_for(year);
            assert_eq!(table.terms.len(), 24);
            assert_eq!(table.terms[0].name, "小寒");
            assert_eq!(table.terms[23].name, "冬至");
            assert!(table.terms.windows(2).all(|w| w[0].date < w[1].date));
            assert!(table
                .terms
                .iter()
                .all(|t| date(&t.date).unwrap().year() == year));
            let expected = match year {
                2024 => [
                    ("立春", "2024-02-04"),
                    ("清明", "2024-04-04"),
                    ("冬至", "2024-12-21"),
                ],
                2025 => [
                    ("立春", "2025-02-03"),
                    ("清明", "2025-04-04"),
                    ("冬至", "2025-12-21"),
                ],
                _ => continue,
            };
            for (name, day) in expected {
                assert!(table.terms.iter().any(|t| t.name == name && t.date == day));
            }
        }
    }
}
