use crate::app::TelemetryRuntime;
use crate::models::User;
use laravel::auth::Authenticated;
use laravel::axum::extract::ws::{WebSocketUpgrade, rejection::WebSocketUpgradeRejection};
use laravel::container::Inject;
use laravel::http::{HeaderMap, IntoResponse, Response, StatusCode};
use std::sync::Arc;

pub async fn telemetry(
    Authenticated(user): Authenticated<User>,
    runtime: Inject<Arc<TelemetryRuntime>>,
    headers: laravel::http::HeaderMap,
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
    let is_admin = user.role.is_admin();

    Response::from_http(ws.on_upgrade(move |socket| async move {
        Arc::clone(&rt.broadcaster)
            .handle_socket(
                socket,
                user_id,
                is_admin,
                Arc::clone(&rt.fleet),
                Arc::clone(&rt.registry),
                Arc::clone(&rt.aggregator),
                Arc::clone(&rt.supervisor),
                Arc::clone(&rt.ssr),
            )
            .await;
    }))
}

pub(crate) fn is_origin_allowed(headers: &HeaderMap, app_url: &str) -> bool {
    let Some(origin_raw) = headers.get("origin").and_then(|v| v.to_str().ok()) else {
        return true;
    };
    let origin_host = extract_host_port(origin_raw);
    let host_header = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let cfg_host = extract_host_port(app_url);

    !origin_host.is_empty()
        && (origin_host.eq_ignore_ascii_case(host_header)
            || (!cfg_host.is_empty() && origin_host.eq_ignore_ascii_case(cfg_host)))
}

fn extract_host_port(url: &str) -> &str {
    let without_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .or_else(|| url.strip_prefix("wss://"))
        .or_else(|| url.strip_prefix("ws://"))
        .unwrap_or(url);
    without_scheme.split('/').next().unwrap_or("")
}
