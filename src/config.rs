use std::{collections::HashMap, fs, io::Write, net::SocketAddr, path::Path};

use serde::{Deserialize, Serialize};

use crate::error::StartupError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub listen: String,
    pub default_tz: String,
    pub modules: Modules,
    pub weather: WeatherConfig,
    pub quote: QuoteConfig,
    pub cache_ttl_seconds: CacheTtlConfig,
    pub ratelimit: RateLimitConfig,
    pub log_level: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Modules {
    pub time: bool,
    pub weather: bool,
    pub quote: bool,
    pub almanac: bool,
    pub poetry: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WeatherConfig {
    pub upstream: String,
    pub app_key: String,
    pub sign: String,
    pub cache_ttl_seconds: u64,
    pub timeout_seconds: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct QuoteConfig {
    pub daily_seed_salt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CacheTtlConfig {
    pub place: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RateLimitConfig {
    /// 总兜底额度：`per_module` 里既没有该模块、也没有 `default` 时用它。
    pub per_minute: u32,
    pub enabled: bool,
    /// 按模块分级的每分钟每 IP 额度。`default` 键是未列出模块的兜底；0 表示该模块不计入限流。
    /// 缺这个字段也能启动（`serde(default)` → 空表 → 全部走 `per_minute`）。
    pub per_module: HashMap<String, u32>,
}

impl RateLimitConfig {
    /// 解析某模块的实际额度；0 表示不计入限流。
    pub fn limit_for(&self, module: &str) -> u32 {
        if !self.enabled {
            return 0;
        }
        self.per_module
            .get(module)
            .or_else(|| self.per_module.get("default"))
            .copied()
            .unwrap_or(self.per_minute)
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:9094".into(),
            default_tz: "Asia/Shanghai".into(),
            modules: Modules::default(),
            weather: WeatherConfig::default(),
            quote: QuoteConfig::default(),
            cache_ttl_seconds: CacheTtlConfig::default(),
            ratelimit: RateLimitConfig::default(),
            log_level: "info".into(),
        }
    }
}

impl Default for Modules {
    fn default() -> Self {
        Self { time: true, weather: true, quote: true, almanac: true, poetry: false }
    }
}

impl Default for WeatherConfig {
    fn default() -> Self {
        Self {
            upstream: "https://weatherapi.market.xiaomi.com/wtr-v3/weather/all".into(),
            app_key: "weather20151024".into(),
            sign: "zUFJoAR2ZVrDy1vF3D07".into(),
            cache_ttl_seconds: 600,
            timeout_seconds: 10,
        }
    }
}

impl Default for QuoteConfig {
    fn default() -> Self {
        Self { daily_seed_salt: "xishu".into() }
    }
}

impl Default for CacheTtlConfig {
    fn default() -> Self {
        Self { place: 3600 }
    }
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        // 按服务分级：语录最紧、天气次之、时间宽松、health 不计入。
        // 本地工具各自 30/min，不挤占语录和时钟的额度；
        // 农历黄历要回看节气且结果一天不变，给 20/min。
        let per_module = [
            ("default", 30u32), ("time", 60), ("weather", 20), ("quote", 10), ("health", 0),
            ("text", 30), ("convert", 30), ("misc", 30), ("image", 30), ("district", 30),
            ("pinyin", 30), ("color", 30), ("almanac", 20),
            ("classroom", 30), ("calendar", 30), ("poetry", 30), ("data", 30),
        ]
            .into_iter()
            .map(|(module, limit)| (module.to_string(), limit))
            .collect();
        Self { per_minute: 30, enabled: true, per_module }
    }
}

impl Config {
    /// 与 CyQuote 一样，配置相对于二进制目录；不存在时只生成一次。
    pub fn load_or_create(dir: &Path) -> Result<(Self, bool), StartupError> {
        let path = dir.join("config.json");
        let mut generated = false;
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                let mut text = serde_json::to_string_pretty(&Self::default())
                    .map_err(|e| StartupError::Config(e.to_string()))?;
                text.push('\n');
                file.write_all(text.as_bytes())
                    .map_err(|e| StartupError::Config(format!("无法写入 {}：{e}", path.display())))?;
                generated = true;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(StartupError::Config(format!("无法创建 {}：{error}", path.display()))),
        }
        let text = fs::read_to_string(&path)
            .map_err(|e| StartupError::Config(format!("无法读取 {}：{e}", path.display())))?;
        let config: Self = serde_json::from_str(&text)
            .map_err(|e| StartupError::Config(format!("{} 不是有效配置：{e}", path.display())))?;
        config.validate()?;
        Ok((config, generated))
    }

    pub fn validate(&self) -> Result<(), StartupError> {
        let address: SocketAddr = self.listen.parse()
            .map_err(|_| StartupError::Config("listen 必须是 IP:端口，如 127.0.0.1:9094".into()))?;
        if address.port() == 9094 && address.ip() != std::net::Ipv4Addr::LOCALHOST {
            return Err(StartupError::Config("9094 端口必须绑定 127.0.0.1".into()));
        }
        self.default_tz.parse::<chrono_tz::Tz>()
            .map_err(|_| StartupError::Config("default_tz 必须是有效 IANA 时区".into()))?;
        let upstream = url::Url::parse(&self.weather.upstream)
            .map_err(|_| StartupError::Config("weather.upstream 必须是有效 HTTP(S) URL".into()))?;
        if !matches!(upstream.scheme(), "https" | "http") || upstream.host_str().is_none() {
            return Err(StartupError::Config("weather.upstream 必须是有效 HTTP(S) URL".into()));
        }
        if self.weather.timeout_seconds == 0 {
            return Err(StartupError::Config("weather.timeout_seconds 必须大于 0".into()));
        }
        if self.ratelimit.enabled && self.ratelimit.per_minute == 0 {
            return Err(StartupError::Config("启用限流时 per_minute 必须大于 0".into()));
        }
        tracing_subscriber::EnvFilter::try_new(&self.log_level)
            .map_err(|_| StartupError::Config("log_level 不是有效 tracing env filter".into()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 老配置没有 per_module 时也必须能启动：整段 ratelimit 走 `RateLimitConfig::default()`，
    /// 于是自动继承文档里的分模块表，而不是 panic/校验失败。
    #[test]
    fn missing_per_module_still_starts() {
        let config: Config = serde_json::from_str(r#"{"ratelimit": {"enabled": true, "per_minute": 45}}"#).unwrap();
        assert_eq!(config.ratelimit.per_minute, 45);
        assert_eq!(config.ratelimit.limit_for("quote"), 10, "缺 per_module 时继承默认表");
        assert_eq!(config.ratelimit.limit_for("health"), 0);
        config.validate().expect("缺 per_module 的配置应合法");
    }

    /// 显式给出 per_module 但没写 default 键时，退回 per_minute。
    #[test]
    fn per_module_without_default_key_uses_per_minute() {
        let config: Config = serde_json::from_str(
            r#"{"ratelimit": {"enabled": true, "per_minute": 45, "per_module": {"quote": 10}}}"#,
        )
        .unwrap();
        assert_eq!(config.ratelimit.limit_for("quote"), 10);
        assert_eq!(config.ratelimit.limit_for("time"), 45, "没有 default 键时用 per_minute 兜底");
    }

    #[test]
    fn per_module_overrides_default_and_zero_means_unlimited() {
        let config: Config = serde_json::from_str(
            r#"{"ratelimit": {"enabled": true, "per_minute": 30,
                "per_module": {"default": 30, "quote": 10, "health": 0}}}"#,
        )
        .unwrap();
        assert_eq!(config.ratelimit.limit_for("quote"), 10);
        assert_eq!(config.ratelimit.limit_for("health"), 0);
        assert_eq!(config.ratelimit.limit_for("time"), 30, "未列出模块落到 default");
    }

    #[test]
    fn shipped_defaults_match_the_documented_table() {
        let limits = RateLimitConfig::default();
        assert_eq!(limits.per_minute, 30);
        assert_eq!(limits.limit_for("default"), 30);
        assert_eq!(limits.limit_for("time"), 60);
        assert_eq!(limits.limit_for("weather"), 20);
        assert_eq!(limits.limit_for("quote"), 10);
        assert_eq!(limits.limit_for("health"), 0);
        // 本地工具：显式给值，绝不落到 unknown。
        for module in ["text", "convert", "misc", "image", "district", "pinyin", "color"] {
            assert_eq!(limits.limit_for(module), 30, "{module} 应按 30/min");
        }
        assert_eq!(limits.limit_for("almanac"), 20, "almanac 按 20/min");
    }
}
