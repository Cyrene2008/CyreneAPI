use std::{cmp::Ordering, fs, path::Path, sync::{Arc, Mutex, RwLock}, time::{Duration, Instant}};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{ApiError, StartupError};

pub const SEARCH_URL: &str = "https://weatherapi.market.xiaomi.com/wtr-v3/location/city/search";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Country,
    Province,
    City,
    District,
    Street,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaceEntry {
    pub standard_name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub pinyin: Vec<String>,
    #[serde(default)]
    pub initials: Vec<String>,
    pub level: Level,
    pub parent: String,
    pub location_key: String,
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Debug, Clone)]
pub struct PlaceMatch {
    pub entry: PlaceEntry,
    pub matched_by: &'static str,
    pub confidence: f64,
}

pub fn normalize(input: &str) -> String {
    input.chars().filter_map(|ch| {
        let ch = match ch {
            '\u{3000}' => ' ',
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(ch as u32 - 0xfee0).unwrap_or(ch),
            _ => ch,
        };
        if ch.is_whitespace() { None } else { Some(ch) }
    }).flat_map(char::to_lowercase).collect()
}

fn variants(query: &str) -> Vec<String> {
    let query = normalize(query);
    let mut result = vec![query.clone()];
    if let Some(last) = query.chars().last() {
        if matches!(last, '市' | '区' | '县' | '镇') {
            let stripped = &query[..query.len() - last.len_utf8()];
            if !stripped.is_empty() { result.push(stripped.to_string()); }
        }
    }
    result
}

/// 按 Unicode 字符而非 UTF-8 字节计算编辑距离。
pub fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut current = vec![i + 1; b.len() + 1];
        for (j, y) in b.iter().enumerate() {
            current[j + 1] = (previous[j + 1] + 1)
                .min(current[j] + 1)
                .min(previous[j] + usize::from(x != *y));
        }
        previous = current;
    }
    previous[b.len()]
}

struct Candidate<'a> {
    entry: &'a PlaceEntry,
    names: Vec<String>,
    pinyin: Vec<String>,
    initials: Vec<String>,
}

fn specific_first(a: &PlaceEntry, b: &PlaceEntry) -> Ordering {
    b.level.cmp(&a.level).then_with(|| a.standard_name.cmp(&b.standard_name))
}

/// 纯函数：五级本地解析；不使用时钟、网络、日志或可变全局状态。
/// 上游依赖由 PlaceResolver 单独注入，第六级可用 mock 完全离线测试。
pub fn resolve_local(entries: &[PlaceEntry], query: &str) -> Option<PlaceMatch> {
    resolve_local_filtered(entries, query, None)
}

/// 与 `resolve_local` 相同，但当 `level` 给定时只在该层级的条目里找。
/// 用于 `/v1/district?level=` 这类「先定层级再匹配」的查询。
pub fn resolve_local_filtered(entries: &[PlaceEntry], query: &str, level: Option<Level>) -> Option<PlaceMatch> {
    let queries = variants(query);
    if queries[0].is_empty() { return None; }
    let candidates: Vec<_> = entries.iter()
        .filter(|entry| level.is_none_or(|wanted| entry.level == wanted))
        .map(|entry| Candidate {
        entry,
        names: std::iter::once(&entry.standard_name).chain(entry.aliases.iter()).map(|s| normalize(s)).collect(),
        pinyin: entry.pinyin.iter().map(|s| normalize(s)).collect(),
        initials: entry.initials.iter().map(|s| normalize(s)).collect(),
    }).collect();
    let stages = [("exact", 1.0), ("pinyin", 0.95), ("prefix", 0.85), ("contains", 0.7), ("fuzzy", 0.6)];
    for (stage, confidence) in stages {
        let mut hits: Vec<(&PlaceEntry, usize)> = Vec::new();
        for candidate in &candidates {
            let mut best = None;
            for query in &queries {
                let distance = match stage {
                    "exact" => candidate.names.iter().any(|name| name == query).then_some(0),
                    "pinyin" => candidate.pinyin.iter().chain(candidate.initials.iter()).any(|name| name == query).then_some(0),
                    "prefix" => candidate.names.iter().chain(candidate.pinyin.iter()).any(|name| name.starts_with(query)).then_some(0),
                    "contains" => candidate.names.iter().any(|name| name.contains(query)).then_some(0),
                    "fuzzy" if query.chars().count() >= 3 => candidate.names.iter().chain(candidate.pinyin.iter())
                        .filter(|name| name.chars().count() >= 3)
                        .map(|name| edit_distance(query, name)).filter(|distance| *distance <= 2).min(),
                    _ => None,
                };
                if let Some(distance) = distance { best = Some(best.map_or(distance, |old: usize| old.min(distance))); }
            }
            if let Some(distance) = best { hits.push((candidate.entry, distance)); }
        }
        hits.sort_by(|(a, ad), (b, bd)| ad.cmp(bd).then_with(|| specific_first(a, b)));
        if let Some((entry, _)) = hits.first() {
            return Some(PlaceMatch { entry: (*entry).clone(), matched_by: stage, confidence });
        }
    }
    None
}

/// 已明确属于范围外的地区直接拒绝，尤其避免“台湾”等短输入误走模糊匹配。
/// 未知名称还须经过上游 affiliation + weathercn 双重大陆校验，不能接受海外站。
pub fn outside_mainland(query: &str) -> bool {
    let query = normalize(query);
    const EXCLUDED: &[&str] = &[
        "香港", "澳门", "澳門", "台湾", "台灣", "臺灣", "台北", "臺北", "新北", "高雄", "台中", "臺中", "台南", "臺南",
        "基隆", "花莲", "花蓮", "屏东", "屏東", "澎湖", "金门", "金門", "马祖", "馬祖",
        "hongkong", "macau", "macao", "taiwan", "taipei", "taibei", "kaohsiung",
        "日本", "韩国", "韓國", "朝鲜", "新加坡", "美国", "美國", "英国", "英國", "法国", "法國", "德国", "德國",
        "意大利", "加拿大", "澳大利亚", "俄罗斯", "越南", "泰国", "印度", "马来西亚", "印度尼西亚",
        "东京", "東京", "首尔", "纽约", "紐約", "伦敦", "倫敦", "巴黎", "洛杉矶", "悉尼", "大阪", "曼谷",
        "tokyo", "seoul", "newyork", "london", "paris", "sydney", "osaka", "bangkok",
        "japan", "korea", "singapore", "unitedstates", "unitedkingdom", "france", "germany", "canada", "australia",
    ];
    EXCLUDED.iter().any(|region| query.contains(region))
}

fn valid_entry(entry: &PlaceEntry) -> bool {
    let Some(number) = entry.location_key.strip_prefix("weathercn:") else { return false; };
    !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
        && !entry.standard_name.trim().is_empty()
        && entry.latitude.is_finite() && (-90.0..=90.0).contains(&entry.latitude)
        && entry.longitude.is_finite() && (-180.0..=180.0).contains(&entry.longitude)
        && !outside_mainland(&entry.standard_name) && !outside_mainland(&entry.parent)
}

pub fn load_index(path: &Path) -> Result<Vec<PlaceEntry>, StartupError> {
    let text = fs::read_to_string(path).map_err(|e| StartupError::Data {
        path: path.to_path_buf(), message: format!("必需地名索引无法读取：{e}"),
    })?;
    let entries: Vec<PlaceEntry> = json5::from_str(&text).map_err(|e| StartupError::Data {
        path: path.to_path_buf(), message: format!("地名 JSONC 格式错误：{e}"),
    })?;
    if entries.is_empty() {
        return Err(StartupError::Data { path: path.to_path_buf(), message: "必需地名索引不能为空".into() });
    }
    if entries.iter().any(|entry| !valid_entry(entry)) {
        return Err(StartupError::Data { path: path.to_path_buf(), message: "地名必须是有效大陆 weathercn 站点与经纬度".into() });
    }
    let mut names = std::collections::HashSet::new();
    if entries.iter().any(|entry| !names.insert(&entry.standard_name)) {
        return Err(StartupError::Data { path: path.to_path_buf(), message: "地名索引的 standard_name 重复".into() });
    }
    Ok(entries)
}

#[async_trait]
pub trait PlaceSearch: Send + Sync {
    async fn search(&self, query: &str) -> Result<Option<PlaceEntry>, ApiError>;
}

pub struct XiaomiSearch {
    client: reqwest::Client,
    app_key: String,
    sign: String,
}

impl XiaomiSearch {
    pub fn new(client: reqwest::Client, app_key: String, sign: String) -> Self {
        Self { client, app_key, sign }
    }
}

fn coordinate(value: Option<&Value>) -> Result<f64, ApiError> {
    value.and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
        .filter(|v| v.is_finite()).ok_or(ApiError::Upstream("地名上游返回了无效坐标"))
}

/// 仅取第一条；若第一条是海外/港澳台则拒绝，不另找海外站或绕道兜底。
pub fn entry_from_search_row(row: &Value) -> Result<Option<PlaceEntry>, ApiError> {
    let affiliation = row.get("affiliation").and_then(Value::as_str).unwrap_or("");
    let name = row.get("name").and_then(Value::as_str).ok_or(ApiError::Upstream("地名上游缺少 name"))?;
    let key = row.get("locationKey").and_then(Value::as_str).ok_or(ApiError::Upstream("地名上游缺少 locationKey"))?;
    if !affiliation.contains("中国") || outside_mainland(affiliation) || outside_mainland(name) || !key.starts_with("weathercn:") {
        return Ok(None);
    }
    let parent = affiliation.split(',').next().unwrap_or("中国").trim();
    let level = if name.ends_with('镇') || name.ends_with("街道") {
        Level::Street
    } else if name.ends_with('区') || name.ends_with('县') {
        Level::District
    } else if ["北京市", "上海市", "天津市", "重庆市"].contains(&name) {
        Level::Province
    } else {
        Level::City
    };
    let standard_name = if parent == "中国" || parent == name { name.to_string() } else { format!("{parent} {name}") };
    let entry = PlaceEntry {
        standard_name, aliases: vec![name.to_string()], pinyin: vec![], initials: vec![], level,
        parent: parent.to_string(), location_key: key.to_string(),
        latitude: coordinate(row.get("latitude"))?, longitude: coordinate(row.get("longitude"))?,
    };
    if !valid_entry(&entry) { return Err(ApiError::Upstream("地名上游返回了无效大陆站点")); }
    Ok(Some(entry))
}

#[async_trait]
impl PlaceSearch for XiaomiSearch {
    async fn search(&self, query: &str) -> Result<Option<PlaceEntry>, ApiError> {
        if outside_mainland(query) { return Ok(None); }
        let response = self.client.get(SEARCH_URL).query(&[
            ("name", query), ("appKey", self.app_key.as_str()), ("sign", self.sign.as_str()), ("locale", "zh_cn"),
        ]).send().await.map_err(|_| ApiError::Upstream("地名搜索上游请求失败"))?
            .error_for_status().map_err(|_| ApiError::Upstream("地名搜索上游返回错误状态"))?;
        let data: Value = response.json().await.map_err(|_| ApiError::Upstream("地名搜索上游不是有效 JSON"))?;
        let rows = data.as_array().ok_or(ApiError::Upstream("地名搜索上游不是数组"))?;
        match rows.first() { Some(row) => entry_from_search_row(row), None => Ok(None) }
    }
}

pub struct PlaceResolver {
    local: RwLock<Vec<PlaceEntry>>,
    dynamic: Mutex<Vec<(PlaceEntry, Instant)>>,
    search: Arc<dyn PlaceSearch>,
    ttl: Duration,
}

impl PlaceResolver {
    pub fn new(entries: Vec<PlaceEntry>, search: Arc<dyn PlaceSearch>, ttl: Duration) -> Self {
        Self { local: RwLock::new(entries), dynamic: Mutex::new(Vec::new()), search, ttl }
    }

    pub fn local_count(&self) -> usize {
        self.local.read().map(|entries| entries.len()).unwrap_or(0)
    }

    /// 热重载地名索引：替换本地数据并清空动态缓存。
    pub fn reload(&self, entries: Vec<PlaceEntry>) {
        *self.local.write().unwrap_or_else(|error| error.into_inner()) = entries;
        self.dynamic.lock().unwrap_or_else(|error| error.into_inner()).clear();
    }

    /// 只查本地索引（含进程内上游写回的条目），绝不触发上游请求。
    pub fn resolve_local_with_level(&self, query: &str, level: Option<Level>) -> Option<PlaceMatch> {
        let mut entries = self.local.read().unwrap_or_else(|error| error.into_inner()).clone();
        {
            let now = Instant::now();
            let mut dynamic = self.dynamic.lock().unwrap_or_else(|e| e.into_inner());
            dynamic.retain(|(_, expires)| *expires > now);
            entries.extend(dynamic.iter().map(|(entry, _)| entry.clone()));
        }
        resolve_local_filtered(&entries, query, level)
    }

    pub async fn resolve(&self, query: &str) -> Result<PlaceMatch, ApiError> {
        let normalized = normalize(query);
        if normalized.is_empty() {
            return Err(ApiError::BadRequest("place 不能为空", "试试南岸区 或 nanan"));
        }
        if normalized.chars().count() > 128 {
            return Err(ApiError::BadRequest("place 过长", "请使用不超过 128 字的公开地名"));
        }
        if outside_mainland(&normalized) {
            return Err(ApiError::NotFound("仅支持中国大陆地点", "港澳台与海外地点不提供天气兜底"));
        }
        tracing::debug!(place = query, "解析公开地名");
        let mut entries = self.local.read().unwrap_or_else(|error| error.into_inner()).clone();
        {
            let now = Instant::now();
            let mut dynamic = self.dynamic.lock().unwrap_or_else(|e| e.into_inner());
            dynamic.retain(|(_, expires)| *expires > now);
            entries.extend(dynamic.iter().map(|(entry, _)| entry.clone()));
        }
        if let Some(found) = resolve_local(&entries, &normalized) { return Ok(found); }
        let mut entry = self.search.search(&normalized).await?
            .ok_or(ApiError::NotFound("地点没有认出来", "试试南岸区 或 nanan"))?;
        if !valid_entry(&entry) {
            return Err(ApiError::NotFound("仅支持中国大陆地点", "港澳台与海外地点不提供天气兜底"));
        }
        if !entry.aliases.iter().any(|alias| normalize(alias) == normalized) {
            entry.aliases.push(normalized);
        }
        if !self.ttl.is_zero() {
            if let Some(expires) = Instant::now().checked_add(self.ttl) {
                let mut dynamic = self.dynamic.lock().unwrap_or_else(|e| e.into_inner());
                // 同一地点复用内存条目并合并查询别名，重启后全部消失。
                if let Some((old, deadline)) = dynamic.iter_mut().find(|(old, _)| old.standard_name == entry.standard_name && old.location_key == entry.location_key) {
                    for alias in &entry.aliases {
                        if !old.aliases.contains(alias) { old.aliases.push(alias.clone()); }
                    }
                    *deadline = expires;
                } else {
                    dynamic.push((entry.clone(), expires));
                }
            }
        }
        Ok(PlaceMatch { entry, matched_by: "upstream", confidence: 0.5 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(level: Level) -> PlaceEntry {
        PlaceEntry {
            standard_name: format!("南岸{level:?}"), aliases: vec!["南岸".into()],
            pinyin: vec!["nanan".into()], initials: vec!["na".into()], level,
            parent: "重庆市".into(), location_key: "weathercn:101044000".into(),
            latitude: 29.542, longitude: 106.667,
        }
    }

    #[test]
    fn levels_take_the_more_specific_match() {
        let entries = vec![entry(Level::City), entry(Level::District), entry(Level::Street)];
        assert_eq!(resolve_local(&entries, "南岸").unwrap().entry.level, Level::Street);
        assert_eq!(resolve_local(&entries, "na").unwrap().entry.level, Level::Street);
    }

    #[test]
    fn unicode_normalization_and_edit_distance() {
        assert_eq!(normalize("　ＮａＮＡｎ　"), "nanan");
        assert_eq!(normalize(" 重庆 市 南岸区 "), "重庆市南岸区");
        assert_eq!(edit_distance("南岸区", "南案区"), 1);
        assert_eq!(edit_distance("重庆", "重庆市"), 1);
    }
}
