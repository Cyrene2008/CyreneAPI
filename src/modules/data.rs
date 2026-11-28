//! 公开数值样本的描述统计，不保留输入。
use axum::{extract::RawQuery, Json};
use serde::Serialize;

use super::{check_bytes, Params};
use crate::error::ApiError;

#[derive(Serialize)]
pub struct Statistics {
    count: usize,
    min: f64,
    max: f64,
    sum: f64,
    mean: f64,
    median: f64,
    population_stddev: f64,
}

pub async fn statistics(RawQuery(raw): RawQuery) -> Result<Json<Statistics>, ApiError> {
    let params = Params::new(raw.as_deref());
    let raw = params.one("values")?.ok_or(ApiError::BadRequest(
        "缺少 values 参数", "例如 /v1/data/statistics?values=2,3,3,4",
    ))?;
    check_bytes(raw, 4096, "values 最长 4096 字节")?;
    let mut values = Vec::new();
    // 补偿求和，减小一串很大的正负数相抵时丢掉小数项的误差。
    let (mut sum, mut correction) = (0.0_f64, 0.0_f64);
    for token in raw.split(',') {
        if values.len() == 200 {
            return Err(ApiError::BadRequest("样本太多", "单次支持 1–200 个数"));
        }
        let x = token.trim().parse::<f64>().ok().filter(|x| x.abs() <= 1e12)
            .ok_or(ApiError::BadRequest("样本不是有效数值", "请传逗号分隔的有限数值，绝对值不超过 10 的 12 次方"))?;
        let t = sum + x;
        correction += if sum.abs() >= x.abs() { (sum - t) + x } else { (x - t) + sum };
        sum = t;
        values.push(x);
    }
    let sum = sum + correction;
    values.sort_unstable_by(f64::total_cmp);
    let count = values.len();
    let mean = sum / count as f64;
    let median = (values[(count - 1) / 2] + values[count / 2]) / 2.0;
    let variance = values.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / count as f64;
    Ok(Json(Statistics {
        count, min: values[0], max: values[count - 1], sum, mean, median,
        population_stddev: variance.sqrt(),
    }))
}
