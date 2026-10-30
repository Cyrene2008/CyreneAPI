//! 行政区划查询：只读本地 `data/places.jsonc` 的五级解析（精确/拼音/前缀/包含/模糊），
//! 不走上游兜底，认不出就是 404。`level` 可按层级过滤候选集。

use std::sync::Arc;

use axum::{extract::{RawQuery, State}, http::{header, HeaderValue}, response::{IntoResponse, Response}, Json};
use serde::Serialize;

use super::Params;
use crate::{
    error::ApiError,
    place::{normalize, outside_mainland, Level},
    state::AppState,
};

#[derive(Serialize)]
pub struct DistrictResponse {
    query: String,
    standard_name: String,
    level: &'static str,
    parent: String,
    location_key: String,
    latitude: f64,
    longitude: f64,
    aliases: Vec<String>,
    pinyin: Vec<String>,
    initials: Vec<String>,
    matched_by: &'static str,
    confidence: f64,
}

fn level_name(level: Level) -> &'static str {
    match level {
        Level::Country => "country",
        Level::Province => "province",
        Level::City => "city",
        Level::District => "district",
        Level::Street => "street",
    }
}

fn parse_level(value: Option<&str>) -> Result<Option<Level>, ApiError> {
    let Some(value) = value else { return Ok(None); };
    match value.to_ascii_lowercase().as_str() {
        "province" => Ok(Some(Level::Province)),
        "city" => Ok(Some(Level::City)),
        "district" => Ok(Some(Level::District)),
        "street" => Ok(Some(Level::Street)),
        _ => Err(ApiError::BadRequest("level 不支持", "level 仅支持 province、city、district、street")),
    }
}

pub async fn get(State(state): State<Arc<AppState>>, RawQuery(raw): RawQuery) -> Result<Response, ApiError> {
    let params = Params::new(raw.as_deref());
    let query = params.one("query")?.ok_or(ApiError::BadRequest(
        "缺少 query 参数",
        "试试 /v1/district?query=南岸",
    ))?;
    let normalized = normalize(query);
    if normalized.is_empty() {
        return Err(ApiError::BadRequest("query 不能为空", "试试南岸区 或 nanan"));
    }
    if normalized.chars().count() > 128 {
        return Err(ApiError::BadRequest("query 过长", "请使用不超过 128 字的地名"));
    }
    let level = parse_level(params.one("level")?)?;
    // 范围外地区直接 404，既不走本地模糊匹配，也不走上游。
    if outside_mainland(&normalized) {
        return Err(ApiError::NotFound("仅支持中国大陆地点", "港澳台与海外地点不提供行政区划"));
    }
    let found = state.places.resolve_local_with_level(query, level).ok_or(ApiError::NotFound(
        "地点没有认出来",
        "试试南岸区、nanan 或 长生桥；v1 只查本地索引，不走上游",
    ))?;
    let response = Json(DistrictResponse {
        query: query.to_string(),
        standard_name: found.entry.standard_name,
        level: level_name(found.entry.level),
        parent: found.entry.parent,
        location_key: found.entry.location_key,
        latitude: found.entry.latitude,
        longitude: found.entry.longitude,
        aliases: found.entry.aliases,
        pinyin: found.entry.pinyin,
        initials: found.entry.initials,
        matched_by: found.matched_by,
        confidence: found.confidence,
    })
    .into_response();
    // 工具类接口没有「限时有效」的语义，统一 no-store，免得哪天换索引时中间层还端旧名字。
    let mut response = response;
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}
