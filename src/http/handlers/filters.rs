use crate::app::TelemetryRuntime;
use crate::http::handlers::{app_fail, record_audit};
use crate::models::{FilterPreset, User};
use crate::telemetry::filter_engine::ActiveFilterRules;
use laravel::auth::Authenticated;
use laravel::container::Inject;
use laravel::http::{HeaderMap, Json};
use laravel::model::create;
use laravel::validation::ValidRequest;
use serde_json::json;
use std::sync::Arc;

#[laravel::input]
#[validate(authenticated)]
pub struct ApplyFilterBody {
    pub rssi_min: i8,
    pub uuid: String,
    pub majors: String,
    #[serde(default)]
    pub reject_unknown: bool,
    pub max_drift_sec: u32,
}

#[laravel::input]
#[validate(authenticated)]
pub struct SavePresetBody {
    #[validate(required, max_length(80))]
    pub name: String,
    pub scope: Option<String>,
    pub rssi_min: i8,
    pub uuid: String,
    pub majors: String,
    #[serde(default)]
    pub reject_unknown: bool,
    pub max_drift_sec: u32,
}

pub async fn apply(
    Authenticated(user): Authenticated<User>,
    runtime: Inject<Arc<TelemetryRuntime>>,
    body: ValidRequest<ApplyFilterBody>,
) -> Json<serde_json::Value> {
    let rules = parse_rules(
        body.rssi_min,
        &body.uuid,
        &body.majors,
        body.reject_unknown,
        body.max_drift_sec,
    );
    *runtime.filter_rules.write() = rules.clone();
    runtime.broadcaster.push_toast(
        "info",
        &format!("Filter rules updated (RSSI >= {} dBm)", rules.rssi_min),
    );

    record_audit(
        Some(&user),
        "filter.applied",
        "telemetry",
        "global",
        json!(&rules),
        Some(body.request().headers()),
    )
    .await;

    Json(json!({ "ok": true, "rules": rules }))
}

pub async fn save_preset(
    Authenticated(user): Authenticated<User>,
    body: ValidRequest<SavePresetBody>,
) -> laravel::Result<Json<serde_json::Value>> {
    let name = body.name.trim();
    if name.is_empty() || name.len() > 80 {
        return Err(app_fail("preset name must be 1..80 chars"));
    }

    let rules = parse_rules(
        body.rssi_min,
        &body.uuid,
        &body.majors,
        body.reject_unknown,
        body.max_drift_sec,
    );

    let preset = create!(FilterPreset {
        name: name.to_owned(),
        scope_gateway_key: body
            .scope
            .clone()
            .filter(|s| !s.trim().is_empty() && s != "all"),
        rules: json!(&rules),
        is_default: false,
        created_by: Some(user.id),
    })
    .await?;

    record_audit(
        Some(&user),
        "filter.preset_saved",
        "filter_preset",
        &preset.id.to_string(),
        json!({ "name": preset.name }),
        Some(body.request().headers()),
    )
    .await;

    Ok(Json(
        json!({ "ok": true, "id": preset.id, "name": preset.name }),
    ))
}

pub async fn reset(
    Authenticated(user): Authenticated<User>,
    headers: HeaderMap,
    runtime: Inject<Arc<TelemetryRuntime>>,
) -> Json<serde_json::Value> {
    let defaults = runtime.config.default_filter.clone();
    *runtime.filter_rules.write() = defaults;
    runtime.registry.reset_view_state();
    runtime.fleet.reset_counters();
    runtime.aggregator.reset();
    runtime
        .broadcaster
        .push_toast("info", "Telemetry buffers and filters reset");

    record_audit(
        Some(&user),
        "filter.reset",
        "telemetry",
        "global",
        json!({}),
        Some(&headers),
    )
    .await;

    Json(json!({ "ok": true }))
}

fn parse_rules(
    rssi_min: i8,
    uuid: &str,
    majors: &str,
    reject_unknown: bool,
    max_drift_sec: u32,
) -> ActiveFilterRules {
    let parsed_majors = majors
        .split(',')
        .filter_map(|s| s.trim().parse::<u16>().ok())
        .collect();
    ActiveFilterRules {
        rssi_min: rssi_min.clamp(-120, 0),
        uuid: uuid.trim().to_owned(),
        majors: parsed_majors,
        reject_unknown,
        max_drift_sec: max_drift_sec.min(86_400),
    }
}
