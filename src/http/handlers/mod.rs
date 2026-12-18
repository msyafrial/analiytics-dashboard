pub mod audit;
pub mod auth;
pub mod brokers;
pub mod dashboard;
pub mod exports;
pub mod filters;
pub mod gateways;
pub mod reader;
pub mod ws;

use crate::models::{AuditLog, User};
use laravel::http::HeaderMap;
use laravel::model::create;
use serde_json::Value;

pub fn app_fail(msg: impl Into<String>) -> laravel::Error {
    std::io::Error::other(msg.into()).into()
}

pub async fn record_audit(
    user: Option<&User>,
    action: &str,
    target_type: &str,
    target_id: &str,
    metadata: Value,
    headers: Option<&HeaderMap>,
) {
    let ip_address = headers.and_then(|h| {
        h.get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.split(',').next().unwrap_or("").trim().to_owned())
            .filter(|s| !s.is_empty())
    });
    let user_agent = headers.and_then(|h| {
        h.get("user-agent")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.chars().take(180).collect::<String>())
    });

    let _ = create!(AuditLog {
        user_id: user.map(|u| u.id),
        action: action.to_owned(),
        target_type: target_type.to_owned(),
        target_id: target_id.to_owned(),
        metadata,
        ip_address,
        user_agent,
    })
    .await;
}
