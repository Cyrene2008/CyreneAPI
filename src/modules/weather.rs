use std::sync::Arc;

use axum::{extract::{RawQuery, State}, http::{header, HeaderValue}, response::{IntoResponse, Response}, Json};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::Serialize;
use serde_json::{json, Value};

use crate::{error::ApiError, place::PlaceMatch, state::AppState};
use super::{enabled, Params};

// 小米 weathercn 常见码 0–30；未知码保留 weather_code，文本为“未知”。
pub const WEATHER_TEXTS: [&str; 31] = [
    "晴", "多云", "阴", "阵雨", "雷阵雨", "雷阵雨伴有冰雹", "雨夹雪", "小雨", "中雨", "大雨",
    "暴雨", "大暴雨", "特大暴雨", "阵雪", "小雪", "中雪", "大雪", "暴雪", "雾", "冻雨", "沙尘暴",
    "小到中雨", "中到大雨", "大到暴雨", "暴雨到大暴雨", "大暴雨到特大暴雨", "小到中雪", "中到大雪", "大到暴雪", "浮尘", "扬沙",
];

pub fn weather_text(code: &str) -> &'static str {
    code.parse::<usize>().ok().and_then(|index| WEATHER_TEXTS.get(index)).copied().unwrap_or("未知")
}

#[derive(Debug, Clone, Serialize)]
pub struct Current {
    pub temperature: f64,
    pub feels_like: Option<f64>,
    pub humidity: Option<f64>,
    pub pressure: Option<f64>,
    pub weather_code: String,
    pub weather_text: String,
    pub wind_direction: Option<f64>,
    pub wind_speed: Option<f64>,
    pub uv_index: Option<String>,
    pub pub_time: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Daily {
    pub date: String,
    pub temp_high: Option<f64>,
    pub temp_low: Option<f64>,
    pub sunrise: Option<String>,
    pub sunset: Option<String>,
    pub precip_probability: Option<f64>,
    pub aqi: Option<f64>,
}

#[derive(Clone)]
pub struct WeatherPayload {
    pub current: Current,
    pub daily: Vec<Daily>,
    pub fetched_at: String,
    pub raw: Value,
}

#[derive(Serialize)]
struct PlaceResponse {
    query: String,
    standard_name: String,
    location_key: String,
    matched_by: &'static str,
    confidence: f64,
    latitude: f64,
    longitude: f64,
}

impl PlaceResponse {
    fn new(query: &str, found: PlaceMatch) -> Self {
        Self {
            query: query.to_string(), standard_name: found.entry.standard_name,
            location_key: found.entry.location_key, matched_by: found.matched_by, confidence: found.confidence,
            latitude: found.entry.latitude, longitude: found.entry.longitude,
        }
    }
}

#[derive(Serialize)]
struct WeatherResponse {
    place: PlaceResponse,
    current: Current,
    daily: Vec<Daily>,
    fetched_at: String,
    cached: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw: Option<Value>,
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str().and_then(|s| s.parse().ok())).filter(|n| n.is_finite())
}

fn string(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned).or_else(|| value.as_number().map(ToString::to_string))
}

/// 从真实 fixture 结构映射；上游缺少可选值时为 null，不用 0 冒充观测。
pub fn map_weather(raw: &Value, days: usize, fetched_at: String) -> Result<WeatherPayload, ApiError> {
    let current = raw.get("current").filter(|v| v.is_object()).ok_or(ApiError::Upstream("天气上游缺少 current"))?;
    let daily = raw.get("forecastDaily").filter(|v| v.is_object()).ok_or(ApiError::Upstream("天气上游缺少 forecastDaily"))?;
    let temperatures = daily.pointer("/temperature/value").and_then(Value::as_array)
        .filter(|values| !values.is_empty()).ok_or(ApiError::Upstream("天气上游没有逐日预报"))?;
    let code = string(&current["weather"]).ok_or(ApiError::Upstream("天气上游缺少天气码"))?;
    let current = Current {
        temperature: number(&current["temperature"]["value"]).ok_or(ApiError::Upstream("天气上游缺少当前温度"))?,
        feels_like: number(&current["feelsLike"]["value"]), humidity: number(&current["humidity"]["value"]),
        pressure: number(&current["pressure"]["value"]), weather_text: weather_text(&code).to_string(), weather_code: code,
        wind_direction: number(&current["wind"]["direction"]["value"]), wind_speed: number(&current["wind"]["speed"]["value"]),
        uv_index: string(&current["uvIndex"]),
        pub_time: string(&current["pubTime"]).ok_or(ApiError::Upstream("天气上游缺少发布时间"))?,
    };
    let pub_date = daily["pubTime"].as_str().and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map(|d| d.date_naive());
    let mut forecast = Vec::new();
    for (index, temperature) in temperatures.iter().take(days).enumerate() {
        let sun = &daily["sunRiseSet"]["value"][index];
        let sunrise = string(&sun["from"]);
        let sunset = string(&sun["to"]);
        let date = sunrise.as_deref().and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map(|d| d.date_naive())
            .or_else(|| pub_date.and_then(|date| date.checked_add_signed(Duration::days(index as i64))))
            .ok_or(ApiError::Upstream("天气上游缺少预报日期"))?;
        forecast.push(Daily {
            date: date.to_string(), temp_high: number(&temperature["from"]), temp_low: number(&temperature["to"]), sunrise, sunset,
            precip_probability: number(&daily["precipitationProbability"]["value"][index]),
            aqi: number(&daily["aqi"]["value"][index]),
        });
    }
    Ok(WeatherPayload {
        current, daily: forecast, fetched_at,
        raw: json!({"current": raw["current"], "forecastDaily": raw["forecastDaily"], "aqi": raw["aqi"]}),
    })
}

pub async fn get(State(state): State<Arc<AppState>>, RawQuery(raw): RawQuery) -> Result<Response, ApiError> {
    enabled(&state, "weather")?;
    let params = Params::new(raw.as_deref());
    let query = params.one("place")?.ok_or(ApiError::BadRequest("缺少 place 参数", "试试 /v1/weather?place=nanan"))?;
    let days = params.number("days", 5, 1, 15, "days 应为 1–15")?;
    let return_raw = params.flag("raw")?;
    let found = state.places.resolve(query).await?;
    let key = format!("{}:{days}", found.entry.location_key);
    let (payload, cached) = if let Some(payload) = state.weather_cache.get(&key) {
        (payload, true)
    } else {
        let cfg = &state.config.weather;
        let latitude = found.entry.latitude.to_string();
        let longitude = found.entry.longitude.to_string();
        let days_string = days.to_string();
        // 参数名称、appKey/sign/isGlobal/locale 严格沿用 SPEC，不拼猜测字段。
        let response = state.client.get(&cfg.upstream).query(&[
            ("latitude", latitude.as_str()), ("longitude", longitude.as_str()),
            ("locationKey", found.entry.location_key.as_str()), ("days", days_string.as_str()),
            ("appKey", cfg.app_key.as_str()), ("sign", cfg.sign.as_str()), ("isGlobal", "false"), ("locale", "zh_cn"),
        ]).send().await.map_err(|_| ApiError::Upstream("天气上游请求失败或超时"))?
            .error_for_status().map_err(|_| ApiError::Upstream("天气上游返回错误状态"))?;
        let raw: Value = response.json().await.map_err(|_| ApiError::Upstream("天气上游不是有效 JSON"))?;
        let fetched_at = Utc::now().with_timezone(&state.timezone).to_rfc3339_opts(SecondsFormat::Secs, false);
        let payload = map_weather(&raw, days, fetched_at)?;
        state.weather_cache.insert(key, payload.clone());
        (payload, false)
    };
    let mut response = Json(WeatherResponse {
        place: PlaceResponse::new(query, found), current: payload.current, daily: payload.daily,
        fetched_at: payload.fetched_at, cached, raw: return_raw.then_some(payload.raw),
    }).into_response();
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=300"));
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_zero_through_thirty_and_unknown() {
        assert_eq!(WEATHER_TEXTS.len(), 31);
        assert_eq!(weather_text("0"), "晴");
        assert_eq!(weather_text("1"), "多云");
        assert_eq!(weather_text("30"), "扬沙");
        assert_eq!(weather_text("999"), "未知");
    }
}
