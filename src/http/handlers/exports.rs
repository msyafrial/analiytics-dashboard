use crate::app::TelemetryRuntime;
use crate::export::csv_exporter::stream_beacons_csv;
use crate::export::xlsx_exporter::{build_rssi_only_workbook, build_telemetry_workbook};
use crate::http::handlers::{app_fail, record_audit};
use crate::models::User;
use crate::telemetry::ssr_renderer::parse_scope_keys;
use crate::telemetry::types::MacAddress;
use futures_util::StreamExt;
use laravel::auth::Authenticated;
use laravel::container::Inject;
use laravel::http::{Download, HeaderMap};
use laravel::prelude::*;
use serde_json::json;
use std::sync::Arc;

#[laravel::query]
pub struct ExportParams {
    pub scope: Option<String>,
    pub mac: Option<String>,
    pub window: Option<u8>,
}

pub async fn csv(
    Authenticated(user): Authenticated<User>,
    headers: HeaderMap,
    runtime: Inject<Arc<TelemetryRuntime>>,
    Query(params): Query<ExportParams>,
) -> Download {
    let scope = params
        .scope
        .as_deref()
        .map(parse_scope_keys)
        .unwrap_or_default();
    record_audit(
        Some(&user),
        "telemetry.export_csv",
        "fleet",
        params.scope.as_deref().unwrap_or("all"),
        json!({ "scope": params.scope }),
        Some(&headers),
    )
    .await;

    let stream =
        stream_beacons_csv(Arc::clone(&runtime.registry), scope).map(|res| res.unwrap_or_default());
    Download::stream("cubeacon-beacons.csv", stream)
}

pub async fn xlsx(
    Authenticated(user): Authenticated<User>,
    headers: HeaderMap,
    runtime: Inject<Arc<TelemetryRuntime>>,
    Query(params): Query<ExportParams>,
) -> laravel::Result<Download> {
    let scope = params
        .scope
        .as_deref()
        .map(parse_scope_keys)
        .unwrap_or_default();
    let target_mac = params
        .mac
        .as_deref()
        .and_then(|s| MacAddress::parse(s).ok());
    let window_sec = params
        .window
        .map(|w| if w <= 10 { 10 } else { 60 })
        .unwrap_or(60);

    record_audit(
        Some(&user),
        "telemetry.export_xlsx",
        "fleet",
        params.scope.as_deref().unwrap_or("all"),
        json!({ "scope": params.scope, "mac": params.mac }),
        Some(&headers),
    )
    .await;

    let fleet = Arc::clone(&runtime.fleet);
    let registry = Arc::clone(&runtime.registry);
    let bytes = tokio::task::spawn_blocking(move || {
        build_telemetry_workbook(&fleet, &registry, &scope, target_mac, window_sec)
    })
    .await
    .map_err(|e| app_fail(e.to_string()))?
    .map_err(app_fail)?;

    let body_stream = futures_util::stream::once(async move { bytes::Bytes::from(bytes) });
    Ok(Download::stream("cubeacon-telemetry.xlsx", body_stream))
}

pub async fn rssi_xlsx(
    Authenticated(user): Authenticated<User>,
    headers: HeaderMap,
    runtime: Inject<Arc<TelemetryRuntime>>,
    Query(params): Query<ExportParams>,
) -> laravel::Result<Download> {
    let scope = params
        .scope
        .as_deref()
        .map(parse_scope_keys)
        .unwrap_or_default();
    let target_mac = params
        .mac
        .as_deref()
        .and_then(|s| MacAddress::parse(s).ok());
    let window_sec = params
        .window
        .map(|w| if w <= 10 { 10 } else { 60 })
        .unwrap_or(60);

    record_audit(
        Some(&user),
        "telemetry.export_rssi_xlsx",
        "fleet",
        params.scope.as_deref().unwrap_or("all"),
        json!({ "scope": params.scope, "mac": params.mac, "window": window_sec }),
        Some(&headers),
    )
    .await;

    let registry = Arc::clone(&runtime.registry);
    let bytes = tokio::task::spawn_blocking(move || {
        build_rssi_only_workbook(&registry, &scope, target_mac, window_sec)
    })
    .await
    .map_err(|e| app_fail(e.to_string()))?
    .map_err(app_fail)?;

    let body_stream = futures_util::stream::once(async move { bytes::Bytes::from(bytes) });
    Ok(Download::stream("cubeacon-rssi-chart.xlsx", body_stream))
}
