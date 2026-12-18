use crate::models::{AuditLog, FleetPolicy, User};
use laravel::auth::Authenticated;
use laravel::prelude::*;
use laravel::view::{View, view};

pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<View> {
    user.authorize(FleetPolicy::manage_brokers, ()).await?;

    let logs = AuditLog::query()
        .latest(AuditLog::id)
        .limit(120)
        .get()
        .await
        .unwrap_or_default();

    let rows: Vec<serde_json::Value> = logs
        .into_iter()
        .map(|l| {
            serde_json::json!({
                "id": l.id,
                "user_id": l.user_id.map(|id| id.to_string()).unwrap_or_else(|| "-".to_owned()),
                "action": l.action,
                "target": format!("{}:{}", l.target_type, l.target_id),
                "metadata": l.metadata.to_string(),
                "ip": l.ip_address.unwrap_or_else(|| "-".to_owned()),
                "created_at": l.created_at.to_string(),
            })
        })
        .collect();

    Ok(view(
        "audit.index",
        data! {
            page_title => "Audit Log",
            active_nav => "audit",
            user_name => &user.name,
            user_role => user.role.as_str(),
            is_admin => user.role.is_admin(),
            logs => rows,
        },
    ))
}
