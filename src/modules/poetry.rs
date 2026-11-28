//! 公开古诗选集编进二进制。每个民用日期对应一首完整的诗，所有读者共享。

use std::sync::{Arc, LazyLock};

use axum::{
    extract::{RawQuery, State},
    Json,
};
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

use super::{enabled, Params};
use crate::{error::ApiError, state::AppState};

#[derive(Deserialize, Serialize)]
struct Poem {
    id: String,
    title: String,
    author: String,
    dynasty: String,
    lines: Vec<String>,
}

// 选集的 source_url 留在仓库供逐首校对；展示不依赖外部网页。
static POEMS: LazyLock<Vec<Poem>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../assets/poems.json")).expect("内置古诗选集格式错误")
});

#[derive(Serialize)]
pub struct DailyPoem {
    date: NaiveDate,
    timezone: &'static str,
    poem: &'static Poem,
}

pub async fn daily(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Result<Json<DailyPoem>, ApiError> {
    enabled(&state, "poetry")?;
    daily_for(&Params::new(raw.as_deref()), state.timezone, Utc::now()).map(Json)
}

fn daily_for(params: &Params, default_tz: Tz, now: DateTime<Utc>) -> Result<DailyPoem, ApiError> {
    let tz = match params.one("tz")? {
        Some(value) => value.parse().map_err(|_| {
            ApiError::BadRequest("时区没有认出来", "请使用 IANA 名，如 Asia/Shanghai")
        })?,
        None => default_tz,
    };
    let date = match params.one("date")? {
        Some(value) => value
            .parse::<NaiveDate>()
            .ok()
            .filter(|date| value.len() == 10 && date.year() > 0 && date.to_string() == value)
            .ok_or(ApiError::BadRequest(
                "date 日期格式错误",
                "请传四位年份的有效日期，如 2026-09-01",
            ))?,
        None => now.with_timezone(&tz).date_naive(),
    };
    // 按连续的公历日序轮换，跨年、闰日均不跳首；不读取 IP、随机数或本机日期。
    let index = (i64::from(date.num_days_from_ce()) - 1).rem_euclid(POEMS.len() as i64) as usize;
    Ok(DailyPoem {
        date,
        timezone: tz.name(),
        poem: &POEMS[index],
    })
}

#[derive(Serialize)]
pub struct PoemSearch {
    q: String,
    page: usize,
    page_size: usize,
    total: usize,
    results: Vec<&'static Poem>,
}

pub async fn search(
    State(state): State<Arc<AppState>>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PoemSearch>, ApiError> {
    enabled(&state, "poetry")?;
    search_for(&Params::new(raw.as_deref())).map(Json)
}

fn search_for(params: &Params) -> Result<PoemSearch, ApiError> {
    let q = params.one("q")?.unwrap_or_default();
    if q.chars().count() > 64 {
        return Err(ApiError::BadRequest(
            "检索词过长",
            "q 最多 64 个字符，可搜索诗题、作者或原句",
        ));
    }
    let q = q.trim();
    let page = params.number("page", 1, 1, 10_000, "page 应为 1 到 10000 的整数")?;
    let page_size = params.number("page_size", 10, 1, 20, "page_size 应为 1 到 20 的整数")?;
    let matches: Vec<_> = POEMS
        .iter()
        .filter(|poem| {
            q.is_empty()
                || poem.title.contains(q)
                || poem.author.contains(q)
                || poem.lines.join("").contains(q)
        })
        .collect();
    let total = matches.len();
    let results = matches
        .into_iter()
        .skip((page - 1) * page_size)
        .take(page_size)
        .collect();
    Ok(PoemSearch {
        q: q.to_owned(),
        page,
        page_size,
        total,
        results,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Days;
    use std::collections::HashSet;

    #[test]
    fn catalog_contains_complete_attributed_quatrains_with_unique_ids() {
        assert!(POEMS.len() >= 24);
        let mut ids = HashSet::new();
        for poem in POEMS.iter() {
            assert!(!poem.id.is_empty() && ids.insert(&poem.id));
            assert!(poem
                .id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'));
            assert!(!poem.title.is_empty() && !poem.author.is_empty() && !poem.dynasty.is_empty());
            assert_eq!(poem.lines.len(), 4, "{}", poem.title);
            let length = poem.lines[0].chars().count();
            assert!(
                matches!(length, 6 | 8),
                "五言或七言，末尾另有标点：{}",
                poem.title
            );
            assert!(
                poem.lines
                    .iter()
                    .all(|s| s.chars().count() == length && s.ends_with(['，', '。', '？', '！'])),
                "{}",
                poem.title
            );
        }
    }

    #[test]
    fn civil_dates_rotate_once_per_poem_including_leap_day() {
        let now: DateTime<Utc> = "2024-02-29T17:00:00Z".parse().unwrap();
        let shanghai = chrono_tz::Asia::Shanghai;
        let local = daily_for(&Params::new(None), shanghai, now).unwrap();
        let utc = daily_for(&Params::new(Some("tz=UTC")), shanghai, now).unwrap();
        assert_eq!(local.date.to_string(), "2024-03-01");
        assert_eq!(utc.date.to_string(), "2024-02-29");
        assert_ne!(local.poem.id, utc.poem.id);
        assert_eq!(
            daily_for(&Params::new(Some("date=2024-02-29")), shanghai, now)
                .unwrap()
                .poem
                .id,
            utc.poem.id
        );
        let mut seen = HashSet::new();
        for day in 0..=POEMS.len() {
            let date = utc.date + Days::new(day as u64);
            let daily =
                daily_for(&Params::new(Some(&format!("date={date}"))), shanghai, now).unwrap();
            if day == POEMS.len() {
                assert_eq!(daily.poem.id, utc.poem.id);
            } else {
                assert!(seen.insert(&daily.poem.id));
            }
        }
        for bad in [
            "date=2023-02-29",
            "date=2024-2-29",
            "date=0000-01-01",
            "tz=Mars/Base",
            "date=2024-02-29&date=2024-02-29",
        ] {
            assert!(
                daily_for(&Params::new(Some(bad)), shanghai, now).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn title_author_and_text_search_share_stable_pagination() {
        for query in ["静夜思", "李白", "疑是地上霜。举头"] {
            let response = search_for(&Params::new(Some(&format!("q={query}")))).unwrap();
            assert!(
                response.results.iter().any(|poem| poem.id == "jing-ye-si"),
                "{query}"
            );
        }
        let first = search_for(&Params::new(Some("q=%20%20&page_size=2"))).unwrap();
        let next = search_for(&Params::new(Some("page=2&page_size=2"))).unwrap();
        assert_eq!(first.total, POEMS.len());
        assert_eq!(first.results[0].id, POEMS[0].id);
        assert_eq!(next.results[0].id, POEMS[2].id);
        let empty = search_for(&Params::new(Some("q=不存在的诗句"))).unwrap();
        assert_eq!(empty.total, 0);
        assert!(empty.results.is_empty());
        let past_end = search_for(&Params::new(Some("q=李白&page=10000"))).unwrap();
        assert!(past_end.total >= 2 && past_end.results.is_empty());
        for bad in [
            "page=0",
            "page=10001",
            "page_size=0",
            "page_size=21",
            "q=a&q=b",
        ] {
            assert!(search_for(&Params::new(Some(bad))).is_err(), "{bad}");
        }
        assert!(search_for(&Params::new(Some(&format!("q={}", "春".repeat(65))))).is_err());
    }
}
