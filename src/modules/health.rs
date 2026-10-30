use std::sync::Arc;

use axum::{extract::State, Json};
use chrono::{SecondsFormat, Utc};
use serde::Serialize;

use crate::{config::Modules, state::AppState};

#[derive(Serialize)]
pub struct HealthResponse {
    name: &'static str,
    name_en: &'static str,
    version: &'static str,
    time: String,
    modules: Modules,
}

pub async fn get(State(state): State<Arc<AppState>>) -> Json<HealthResponse> {
    Json(HealthResponse {
        name: "昔枢", name_en: "CyreneAPI", version: env!("CARGO_PKG_VERSION"),
        time: Utc::now().with_timezone(&state.timezone).to_rfc3339_opts(SecondsFormat::Secs, false),
        modules: state.config.modules.clone(),
    })
}
