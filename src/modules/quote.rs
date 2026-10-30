use std::{collections::BTreeMap, fs, path::Path, sync::Arc};

use axum::{extract::{RawQuery, State}, http::{header, HeaderValue}, response::{IntoResponse, Response}, Json};
use chrono::Utc;
use rand::{rngs::StdRng, Rng, SeedableRng};
use serde::{Deserialize, Serialize};

use crate::{error::{ApiError, StartupError}, state::AppState};
use super::{enabled, Params};

#[derive(Debug, Clone, Deserialize)]
pub struct Quote {
    pub value: String,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub author: String,
}

pub type Catalog = BTreeMap<String, Vec<Quote>>;

#[derive(Serialize)]
pub struct QuoteResponse {
    value: String,
    from: String,
    author: String,
    category: Vec<String>,
    source: &'static str,
}

pub fn load_catalog(path: &Path) -> Result<Option<Catalog>, StartupError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(StartupError::Data { path: path.to_path_buf(), message: error.to_string() }),
    };
    let mut catalog: Catalog = json5::from_str(&text)
        .map_err(|e| StartupError::Data { path: path.to_path_buf(), message: format!("语录 JSONC 格式错误：{e}") })?;
    for quotes in catalog.values_mut() { quotes.retain(|quote| !quote.value.trim().is_empty()); }
    catalog.retain(|_, quotes| !quotes.is_empty());
    Ok(Some(catalog))
}

/// 固定 FNV-1a 种子而非平台相关 DefaultHasher；分类先排序去重，再加日期和 salt。
fn daily_seed(salt: &str, date: &str, categories: &[String]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for field in std::iter::once(salt).chain(std::iter::once(date)).chain(categories.iter().map(String::as_str)) {
        for byte in (field.len() as u64).to_le_bytes().iter().chain(field.as_bytes()) {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    hash
}

pub async fn get(State(state): State<Arc<AppState>>, RawQuery(raw): RawQuery) -> Result<Response, ApiError> {
    enabled(&state, "quote")?;
    let params = Params::new(raw.as_deref());
    let count = params.number("count", 1, 1, 10, "count 应为 1–10")?;
    let daily = params.flag("daily")?;
    let mut categories = params.categories();
    if categories.is_empty() { categories = state.quotes.keys().cloned().collect(); }
    if categories.iter().any(|category| !state.quotes.contains_key(category)) {
        return Err(ApiError::NotFound("语录分类不存在", "请使用 data/quotes.jsonc 中的分类"));
    }
    let pool: Vec<&Quote> = categories.iter().flat_map(|category| state.quotes[category].iter()).collect();
    if pool.is_empty() { return Err(ApiError::NotFound("没有可用的语录", "请检查公开语录数据")); }
    let date = Utc::now().with_timezone(&state.timezone).date_naive().to_string();
    let mut rng = if daily {
        StdRng::seed_from_u64(daily_seed(&state.config.quote.daily_seed_salt, &date, &categories))
    } else {
        StdRng::from_rng(&mut rand::rng())
    };
    let mut quotes = Vec::with_capacity(count);
    for _ in 0..count {
        let quote = pool[rng.random_range(0..pool.len())];
        quotes.push(QuoteResponse {
            value: quote.value.clone(), from: quote.from.clone(), author: quote.author.clone(),
            // CyQuote 的 category 表示实际参与抽取的分类列表，保持原有语义。
            category: categories.clone(), source: "CyreneAPI",
        });
    }
    let mut response = if count == 1 {
        Json(quotes.pop().ok_or(ApiError::Internal)?).into_response()
    } else {
        Json(quotes).into_response()
    };
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(
        if daily { "public, max-age=600" } else { "public, max-age=60" }
    ));
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_seed_is_stable_and_salted() {
        let categories = vec!["励志".into(), "温柔".into()];
        assert_eq!(daily_seed("xishu", "2026-10-30", &categories), daily_seed("xishu", "2026-10-30", &categories));
        assert_ne!(daily_seed("xishu", "2026-10-30", &categories), daily_seed("other", "2026-10-30", &categories));
        assert_ne!(daily_seed("xishu", "2026-10-30", &categories), daily_seed("xishu", "2026-10-31", &categories));
    }
}
