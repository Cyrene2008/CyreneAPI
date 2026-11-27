use std::{collections::BTreeMap, fs, net::IpAddr, path::Path, sync::Arc};

use axum::{extract::{RawQuery, State}, http::{header, HeaderValue}, response::{IntoResponse, Response}, Extension, Json};
use chrono::Utc;
use hmac::{Hmac, Mac};
use rand::{rngs::StdRng, Rng, SeedableRng};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::{client_ip::ClientIp, error::{ApiError, StartupError}, state::AppState};
use super::{enabled, Params};

type HmacSha256 = Hmac<Sha256>;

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
pub struct QuoteCategoriesResponse {
    categories: Vec<String>,
    counts: BTreeMap<String, usize>,
    total: usize,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum QuoteCountResponse {
    All { total: usize, categories: BTreeMap<String, usize> },
    One { category: String, count: usize },
}

#[derive(Serialize)]
pub struct QuoteResponse {
    value: String,
    from: String,
    author: String,
    category: Vec<String>,
    source: &'static str,
    /// 仅 `daily=1` 时出现；保持非 daily 响应仍是 CyQuote 的 5 个字段。
    #[serde(skip_serializing_if = "Option::is_none")]
    daily_uuid: Option<String>,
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

fn hex_string(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

fn hmac(key: &str, message: &str) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(key.as_bytes()).expect("HMAC-SHA256 接受任意长度密钥");
    mac.update(message.as_bytes());
    let digest = mac.finalize().into_bytes();
    let mut bytes = [0u8; 32];
    bytes.copy_from_slice(&digest);
    bytes
}

/// 每个「客户端 IP + 本地日期」一个稳定的 UUID（v4 文本形状）。
///
/// 必须用 HMAC 而不是裸哈希：IPv4 只有 43 亿个可能值，`sha256(ip|date)` 可以被离线
/// 枚举出所有 IP 的摘要、反推出发起请求的是哪个 IP，等于把调用方地址泄露给任何拿到
/// 响应的人。HMAC 的 key 是配置里的 `quote.daily_seed_salt`（可随时替换），没有密钥
/// 就无法反推；服务端不落库、不保存 IP，uuid 只是当场算出来的。
pub fn daily_uuid(salt: &str, ip: IpAddr, date: &str) -> String {
    let digest = hmac(salt, &format!("{ip}|{date}"));
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    // 与前一批工具一致，输出 UUID v4 形状；同一输入恒等。
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = hex_string(&bytes);
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

/// `index = HMAC(salt, "<daily_uuid>|<排序去重后的分类，逗号连接>") % 池大小`。
/// 同一 uuid 在同分类集合下恒等；换分类集合会换句，但 uuid 不变。
fn daily_index(salt: &str, daily_uuid: &str, categories: &[String], pool: usize) -> usize {
    let digest = hmac(salt, &format!("{daily_uuid}|{}", categories.join(",")));
    let value = u64::from_be_bytes(digest[..8].try_into().expect("HMAC 输出前 8 字节"));
    (value % pool as u64) as usize
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    RawQuery(raw): RawQuery,
) -> Result<Response, ApiError> {
    enabled(&state, "quote")?;
    let catalog = state.quotes.read().unwrap_or_else(|error| error.into_inner());
    let params = Params::new(raw.as_deref());
    let count = params.number("count", 1, 1, 10, "count 应为 1–10")?;
    let daily = params.flag("daily")?;
    let mut categories = params.categories();
    if categories.is_empty() { categories = catalog.keys().cloned().collect(); }
    if categories.iter().any(|category| !catalog.contains_key(category)) {
        return Err(ApiError::NotFound("语录分类不存在", "请使用 /v1/quote/categories 中的分类"));
    }
    let pool: Vec<&Quote> = categories.iter().flat_map(|category| catalog[category].iter()).collect();
    if pool.is_empty() { return Err(ApiError::NotFound("没有可用的语录", "请检查公开语录数据")); }

    // daily=1 的日期按请求时区的自然日算（缺省 default_tz），同一个 IP 当天不变。
    let daily_uuid = if daily {
        let timezone = params.one("tz")?.unwrap_or(&state.config.default_tz);
        let tz: chrono_tz::Tz = timezone.parse()
            .map_err(|_| ApiError::BadRequest("时区没有认出来", "请使用 IANA 名，如 Asia/Shanghai"))?;
        let date = Utc::now().with_timezone(&tz).date_naive().to_string();
        Some(daily_uuid(&state.config.quote.daily_seed_salt, ip, &date))
    } else {
        None
    };

    let salt = &state.config.quote.daily_seed_salt;
    let mut quotes = Vec::with_capacity(count);
    match &daily_uuid {
        Some(uuid) => {
            // 同一天同一 IP 的第一条就是规范里定义的 index；count>1 时按顺序取后续条目。
            let base = daily_index(salt, uuid, &categories, pool.len());
            for offset in 0..count {
                let quote = pool[(base + offset) % pool.len()];
                quotes.push(QuoteResponse {
                    value: quote.value.clone(), from: quote.from.clone(), author: quote.author.clone(),
                    // CyQuote 的 category 表示实际参与抽取的分类列表，保持原有语义。
                    category: categories.clone(), source: "CyreneAPI",
                    daily_uuid: Some(uuid.clone()),
                });
            }
        }
        None => {
            let mut rng = StdRng::from_rng(&mut rand::rng());
            for _ in 0..count {
                let quote = pool[rng.random_range(0..pool.len())];
                quotes.push(QuoteResponse {
                    value: quote.value.clone(), from: quote.from.clone(), author: quote.author.clone(),
                    category: categories.clone(), source: "CyreneAPI", daily_uuid: None,
                });
            }
        }
    }

    let mut response = if count == 1 {
        Json(quotes.pop().ok_or(ApiError::Internal)?).into_response()
    } else {
        Json(quotes).into_response()
    };
    // daily=1 的内容因人（IP）而异，只能私有缓存；非 daily 是随机句，任何中间层缓存都会
    // 让所有人短时间内看到同一句（nginx 等只认 public/max-age，不区分「随机」语义），
    // 所以必须 no-store，连浏览器都不许存。
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(
        if daily { "private, max-age=600" } else { "no-store" }
    ));
    Ok(response)
}

fn category_counts(catalog: &Catalog) -> BTreeMap<String, usize> {
    catalog.iter().map(|(category, quotes)| (category.clone(), quotes.len())).collect()
}

pub async fn categories(State(state): State<Arc<AppState>>) -> Result<Json<QuoteCategoriesResponse>, ApiError> {
    enabled(&state, "quote")?;
    let catalog = state.quotes.read().unwrap_or_else(|error| error.into_inner());
    let counts = category_counts(&catalog);
    let total: usize = counts.values().sum();
    Ok(Json(QuoteCategoriesResponse { categories: counts.keys().cloned().collect(), counts, total }))
}

pub async fn count(State(state): State<Arc<AppState>>, RawQuery(raw): RawQuery) -> Result<Json<QuoteCountResponse>, ApiError> {
    enabled(&state, "quote")?;
    let catalog = state.quotes.read().unwrap_or_else(|error| error.into_inner());
    let params = Params::new(raw.as_deref());
    let requested = params.one("category")?;
    let counts = category_counts(&catalog);
    let total: usize = counts.values().sum();
    match requested {
        None => Ok(Json(QuoteCountResponse::All { total, categories: counts })),
        Some(category) => {
            if category.contains(',') {
                return Err(ApiError::BadRequest("一次只能查询一个分类", "分类计数不支持逗号分隔"));
            }
            let count = counts.get(category).copied().ok_or_else(|| {
                ApiError::NotFound("语录分类不存在", "请使用 /v1/quote/categories 中的分类")
            })?;
            Ok(Json(QuoteCountResponse::One { category: category.to_string(), count }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(address: &str) -> IpAddr {
        address.parse().unwrap()
    }

    #[test]
    fn category_counts_match_catalog_lengths() {
        let mut catalog = Catalog::new();
        catalog.insert("崩铁".to_string(), vec![
            Quote { value: "a".into(), from: String::new(), author: String::new() },
            Quote { value: "b".into(), from: String::new(), author: String::new() },
        ]);
        catalog.insert("英语".to_string(), vec![
            Quote { value: "c".into(), from: String::new(), author: String::new() },
        ]);
        let counts = category_counts(&catalog);
        assert_eq!(counts["崩铁"], 2);
        assert_eq!(counts["英语"], 1);
        assert_eq!(counts.values().sum::<usize>(), 3);
    }

    #[test]
    fn daily_uuid_is_stable_per_ip_and_date() {
        let a = daily_uuid("xishu", ip("198.51.100.7"), "2026-10-30");
        assert_eq!(a, daily_uuid("xishu", ip("198.51.100.7"), "2026-10-30"), "同 IP 同日必须恒等");
        assert_eq!(a.len(), 36, "必须是 UUID 文本形状：{a}");
        for group in a.split('-') {
            assert!(group.chars().all(|ch| ch.is_ascii_hexdigit()), "UUID 只应有十六进制：{a}");
        }
        let groups: Vec<&str> = a.split('-').collect();
        assert_eq!(groups.iter().map(|g| g.len()).collect::<Vec<_>>(), vec![8, 4, 4, 4, 12]);
        assert_eq!(groups[2].as_bytes()[0], b'4', "版本位应为 4：{a}");
        assert!(matches!(groups[3].as_bytes()[0], b'8' | b'9' | b'a' | b'b'), "变体位不对：{a}");

        assert_ne!(a, daily_uuid("xishu", ip("203.0.113.8"), "2026-10-30"), "换 IP 必须换 uuid");
        assert_ne!(a, daily_uuid("xishu", ip("198.51.100.7"), "2026-10-31"), "换日期必须换 uuid");
        assert_ne!(a, daily_uuid("another-salt", ip("198.51.100.7"), "2026-10-30"), "换 salt 必须换 uuid");
    }

    #[test]
    fn daily_uuid_and_index_match_the_documented_hmmac_vector() {
        // 向量由 Python hmac 独立算出：HMAC-SHA256("xishu", "198.51.100.7|2026-10-30") 前 16 字节。
        let uuid = daily_uuid("xishu", ip("198.51.100.7"), "2026-10-30");
        assert_eq!(uuid, "8cb0efec-47a2-4b41-ac8d-f5eaaa2758c6");

        let categories = vec!["励志".to_string(), "温柔".to_string()];
        let index = daily_index("xishu", &uuid, &categories, 97);
        assert_eq!(index, 37, "同 uuid 同分类必须取出同一条");
        assert!(index < 97);
        // 不同密钥会重新洗牌；只断言落在池内。
        assert!(daily_index("another-salt", &uuid, &categories, 97) < 97);
    }
}
