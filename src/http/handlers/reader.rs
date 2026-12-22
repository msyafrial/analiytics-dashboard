use crate::app::TelemetryRuntime;
use crate::export::csv_exporter::stream_reader_beacons_csv;
use crate::export::xlsx_exporter::{build_reader_rssi_only_workbook, build_reader_workbook};
use crate::http::handlers::ws::is_origin_allowed;
use crate::http::handlers::{app_fail, record_audit};
use crate::models::User;
use crate::telemetry::reader::registry::{ReaderBeaconKey, ReaderFilterRules};
use crate::telemetry::reader::ssr_renderer::{ReaderViewportSubscription, parse_reader_scope};
use futures_util::StreamExt;
use laravel::auth::Authenticated;
use laravel::axum::extract::ws::{WebSocketUpgrade, rejection::WebSocketUpgradeRejection};
use laravel::container::Inject;
use laravel::http::{Download, HeaderMap, IntoResponse, Json, Response, StatusCode};
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use laravel::view::{View, view};
use serde_json::json;
use std::sync::Arc;

#[laravel::input]
#[validate(authenticated)]
pub struct ApplyReaderFilterBody {
    pub rssi_min: i8,
    #[serde(default)]
    pub majors: Option<String>,
    #[serde(default)]
    pub minors: Option<String>,
}

#[laravel::query]
pub struct ReaderExportParams {
    pub scope: Option<String>,
    pub mac: Option<String>,
    pub window: Option<u8>,
    pub overlay: Option<bool>,
}

pub async fn index(
    Authenticated(user): Authenticated<User>,
    runtime: Inject<Arc<TelemetryRuntime>>,
) -> laravel::Result<View> {
    let is_admin = user.role.is_admin();
    let mut sub = ReaderViewportSubscription::new();
    sub.sync_pinned_beacon(&runtime.reader.registry);
    let fragments = runtime.reader.ssr.render_initial_sections(
        &sub,
        &runtime.reader.fleet,
        &runtime.reader.registry,
        &runtime.reader.aggregator,
        &runtime.aggregator,
    );
    let rules = runtime.reader.filter_rules.read().clone();

    let cmd_status = fragments
        .get("command_bar_status")
        .cloned()
        .unwrap_or_default();
    let kpi_grid = fragments.get("kpi_grid").cloned().unwrap_or_default();
    let analytics_strip = fragments
        .get("analytics_strip")
        .cloned()
        .unwrap_or_default();
    let inspector_body = fragments.get("inspector_body").cloned().unwrap_or_default();
    let mac_options = fragments.get("mac_options").cloned().unwrap_or_default();
    let initial_perf = serde_json::to_string(&runtime.reader.aggregator.perf_series(None))
        .unwrap_or_else(|_| "[]".to_owned());

    Ok(view(
        "reader.index",
        data! {
            page_title => "Reader iBeacon",
            active_nav => "reader",
            user_name => &user.name,
            user_email => &user.email,
            user_role => user.role.as_str(),
            is_admin => is_admin,
            cmd_status => cmd_status,
            kpi_grid => kpi_grid,
            analytics_strip => analytics_strip,
            inspector_body => inspector_body,
            mac_options => mac_options,
            initial_perf => initial_perf,
            filter_rssi_min => rules.rssi_min,
            filter_majors => join_u16_csv(&rules.majors),
            filter_minors => join_u16_csv(&rules.minors),
        },
    ))
}

pub async fn ws(
    Authenticated(user): Authenticated<User>,
    runtime: Inject<Arc<TelemetryRuntime>>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    if !is_origin_allowed(&headers, &runtime.config.app_url) {
        return (StatusCode::FORBIDDEN, "WebSocket origin rejected").into_response();
    }

    let ws = match ws {
        Ok(upgrade) => upgrade,
        Err(rej) => {
            return Response::from_http(laravel::axum::response::IntoResponse::into_response(rej));
        }
    };

    if !runtime.broadcaster.try_acquire_slot(user.id) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            "Too many concurrent WebSocket tabs",
        )
            .into_response();
    }

    let rt = Arc::clone(&*runtime);
    let user_id = user.id;

    Response::from_http(ws.on_upgrade(move |socket| async move {
        Arc::clone(&rt.broadcaster)
            .handle_reader_socket(
                socket,
                user_id,
                Arc::clone(&rt.reader),
                Arc::clone(&rt.aggregator),
            )
            .await;
    }))
}

pub async fn apply_filters(
    Authenticated(user): Authenticated<User>,
    runtime: Inject<Arc<TelemetryRuntime>>,
    body: ValidRequest<ApplyReaderFilterBody>,
) -> Json<serde_json::Value> {
    let rules = ReaderFilterRules {
        rssi_min: body.rssi_min.clamp(-120, 0),
        majors: parse_u16_csv(body.majors.as_deref().unwrap_or("")),
        minors: parse_u16_csv(body.minors.as_deref().unwrap_or("")),
    };
    *runtime.reader.filter_rules.write() = rules.clone();
    runtime.broadcaster.push_toast(
        "info",
        &format!("Reader filter updated (RSSI >= {} dBm)", rules.rssi_min),
    );

    record_audit(
        Some(&user),
        "reader_filter.applied",
        "reader_telemetry",
        "global",
        json!(&rules),
        Some(body.request().headers()),
    )
    .await;

    Json(json!({ "ok": true, "rules": rules }))
}

pub async fn reset(
    Authenticated(user): Authenticated<User>,
    headers: HeaderMap,
    runtime: Inject<Arc<TelemetryRuntime>>,
) -> Json<serde_json::Value> {
    *runtime.reader.filter_rules.write() = ReaderFilterRules::default();
    runtime.reader.registry.reset_view_state();
    runtime.reader.fleet.reset_counters();
    runtime.reader.aggregator.reset();
    runtime
        .broadcaster
        .push_toast("info", "Reader buffers and filters reset");

    record_audit(
        Some(&user),
        "reader_filter.reset",
        "reader_telemetry",
        "global",
        json!({}),
        Some(&headers),
    )
    .await;

    Json(json!({ "ok": true }))
}

pub async fn export_csv(
    Authenticated(user): Authenticated<User>,
    headers: HeaderMap,
    runtime: Inject<Arc<TelemetryRuntime>>,
    Query(params): Query<ReaderExportParams>,
) -> Download {
    let scope = params
        .scope
        .as_deref()
        .and_then(parse_reader_scope)
        .map(|s| s.to_string());
    record_audit(
        Some(&user),
        "reader_telemetry.export_csv",
        "reader_fleet",
        scope.as_deref().unwrap_or("all"),
        json!({ "scope": params.scope }),
        Some(&headers),
    )
    .await;

    let stream = stream_reader_beacons_csv(Arc::clone(&runtime.reader.registry), scope)
        .map(|res| res.unwrap_or_default());
    Download::stream("cubeacon-reader-ibeacons.csv", stream)
}

pub async fn export_xlsx(
    Authenticated(user): Authenticated<User>,
    headers: HeaderMap,
    runtime: Inject<Arc<TelemetryRuntime>>,
    Query(params): Query<ReaderExportParams>,
) -> laravel::Result<Download> {
    let scope = params
        .scope
        .as_deref()
        .and_then(parse_reader_scope)
        .map(|s| s.to_string());
    let target_key = params.mac.as_deref().and_then(ReaderBeaconKey::parse);
    let window_sec = params
        .window
        .map(|w| if w <= 10 { 10 } else { 60 })
        .unwrap_or(60);

    record_audit(
        Some(&user),
        "reader_telemetry.export_xlsx",
        "reader_fleet",
        scope.as_deref().unwrap_or("all"),
        json!({ "scope": params.scope, "beacon": params.mac }),
        Some(&headers),
    )
    .await;

    let fleet = Arc::clone(&runtime.reader.fleet);
    let registry = Arc::clone(&runtime.reader.registry);
    let bytes = tokio::task::spawn_blocking(move || {
        build_reader_workbook(&fleet, &registry, scope.as_deref(), target_key, window_sec)
    })
    .await
    .map_err(|e| app_fail(e.to_string()))?
    .map_err(app_fail)?;

    let body_stream = futures_util::stream::once(async move { bytes::Bytes::from(bytes) });
    Ok(Download::stream(
        "cubeacon-reader-telemetry.xlsx",
        body_stream,
    ))
}

pub async fn export_rssi_xlsx(
    Authenticated(user): Authenticated<User>,
    headers: HeaderMap,
    runtime: Inject<Arc<TelemetryRuntime>>,
    Query(params): Query<ReaderExportParams>,
) -> laravel::Result<Download> {
    let scope = params
        .scope
        .as_deref()
        .and_then(parse_reader_scope)
        .map(|s| s.to_string());
    let target_key = params.mac.as_deref().and_then(ReaderBeaconKey::parse);
    let window_sec = params
        .window
        .map(|w| if w <= 10 { 10 } else { 60 })
        .unwrap_or(60);
    let overlay_all = params.overlay.unwrap_or(true);

    record_audit(
        Some(&user),
        "reader_telemetry.export_rssi_xlsx",
        "reader_fleet",
        scope.as_deref().unwrap_or("all"),
        json!({ "scope": params.scope, "beacon": params.mac, "window": window_sec, "overlay": overlay_all }),
        Some(&headers),
    )
    .await;

    let registry = Arc::clone(&runtime.reader.registry);
    let bytes = tokio::task::spawn_blocking(move || {
        build_reader_rssi_only_workbook(
            &registry,
            scope.as_deref(),
            target_key,
            window_sec,
            overlay_all,
        )
    })
    .await
    .map_err(|e| app_fail(e.to_string()))?
    .map_err(app_fail)?;

    let body_stream = futures_util::stream::once(async move { bytes::Bytes::from(bytes) });
    Ok(Download::stream(
        "cubeacon-reader-rssi-chart.xlsx",
        body_stream,
    ))
}

fn parse_u16_csv(raw: &str) -> Vec<u16> {
    raw.split(',')
        .filter_map(|s| s.trim().parse::<u16>().ok())
        .collect()
}

fn join_u16_csv(vals: &[u16]) -> String {
    vals.iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(",")
}
