use std::{path::{Path, PathBuf}, sync::Arc, time::Duration};

use chrono_tz::Tz;

use crate::{cache::Cache, config::Config, error::StartupError,
    modules::{quote::{load_catalog, Catalog}, weather::WeatherPayload},
    place::{load_index, PlaceResolver, PlaceSearch, XiaomiSearch}, ratelimit::RateLimiter};

pub struct AppState {
    pub config: Config,
    pub timezone: Tz,
    pub places: PlaceResolver,
    pub weather_cache: Cache<String, WeatherPayload>,
    pub quotes: Catalog,
    pub ratelimit: RateLimiter,
    pub client: reqwest::Client,
    /// 落地页根目录：二进制同目录的 `www/`，允许不存在。
    pub web_root: PathBuf,
}

impl AppState {
    pub fn load(base: &Path, config: Config) -> Result<Arc<Self>, StartupError> {
        Self::build(base, config, None)
    }

    pub fn load_with_search(base: &Path, config: Config, search: Arc<dyn PlaceSearch>) -> Result<Arc<Self>, StartupError> {
        Self::build(base, config, Some(search))
    }

    fn build(base: &Path, mut config: Config, search: Option<Arc<dyn PlaceSearch>>) -> Result<Arc<Self>, StartupError> {
        config.validate()?;
        let timezone = config.default_tz.parse().map_err(|_| StartupError::Config("default_tz 无效".into()))?;
        // almanac 无论配置如何都不能伪装为已实现。
        config.modules.almanac = false;
        let entries = load_index(&base.join("data/places.jsonc"))?;
        let quotes = match load_catalog(&base.join("data/quotes.jsonc"))? {
            Some(quotes) => quotes,
            None => {
                config.modules.quote = false;
                tracing::warn!("data/quotes.jsonc 缺失，quote 模块自动关闭");
                Catalog::new()
            }
        };
        let timeout = Duration::from_secs(config.weather.timeout_seconds);
        let client = reqwest::Client::builder().use_rustls_tls().timeout(timeout).connect_timeout(timeout)
            .user_agent("CyreneAPI/0.1.0").build()?;
        let search = search.unwrap_or_else(|| Arc::new(XiaomiSearch::new(client.clone(), config.weather.app_key.clone(), config.weather.sign.clone())));
        Ok(Arc::new(Self {
            timezone,
            places: PlaceResolver::new(entries, search, Duration::from_secs(config.cache_ttl_seconds.place)),
            weather_cache: Cache::new(Duration::from_secs(config.weather.cache_ttl_seconds)),
            quotes, ratelimit: RateLimiter::new(&config.ratelimit), client, config,
            // 落地页与 config.json、data/ 一样按二进制目录定位，缺失不报错。
            web_root: base.join("www"),
        }))
    }
}
