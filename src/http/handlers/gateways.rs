use crate::app::TelemetryRuntime;
use crate::http::handlers::record_audit;
use crate::models::{FleetPolicy, Gateway, User};
use crate::security::cmd_signer::{GatewayCommandKind, build_signed_command_json};
use crate::telemetry::mqtt_client::OutboundMqttCommand;
use crate::telemetry::types::{GatewayId, GatewayKey, TopicPrefix};
use laravel::auth::Authenticated;
use laravel::container::Inject;
use laravel::db::{self, col};
use laravel::http::{HeaderMap, Json, Redirect, StatusCode};
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use secrecy::ExposeSecret;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

static NEXT_CMD_SEQ: AtomicU32 = AtomicU32::new(100);

#[derive(Deserialize)]
pub struct GatewayCmdPath {
    pub prefix: String,
    pub gateway_id: String,
}

#[laravel::input]
#[validate(authenticated)]
pub struct CommandBody {
    #[validate(required)]
    pub cmd: String,
}

#[laravel::input]
#[validate(authenticated)]
pub struct AliasForm {
    #[validate(max_length(64))]
    pub alias: String,
    #[validate(max_length(64))]
    pub zone: String,
    pub gateway_admin_user: Option<String>,
    pub gateway_admin_pass: Option<String>,
}

pub async fn command(
    Authenticated(user): Authenticated<User>,
    Params(path): Params<GatewayCmdPath>,
    runtime: Inject<Arc<TelemetryRuntime>>,
    body: ValidRequest<CommandBody>,
) -> laravel::Result<(StatusCode, Json<serde_json::Value>)> {
    let Ok(prefix) = TopicPrefix::parse(&path.prefix) else {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "message": "Invalid topic prefix" })),
        ));
    };
    let Ok(device_id) = GatewayId::parse(&path.gateway_id) else {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "message": "Invalid gateway id" })),
        ));
    };

    let Some(cmd_kind) = GatewayCommandKind::parse(&body.cmd) else {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "message": "Unknown gateway command" })),
        ));
    };

    if matches!(cmd_kind, GatewayCommandKind::Reboot) {
        user.authorize(FleetPolicy::send_reboot, ()).await?;
    } else {
        user.authorize(FleetPolicy::send_operational_cmd, ())
            .await?;
    }

    let gw_row = Gateway::query()
        .filter(col("topic_prefix").eq(prefix.as_str()))
        .filter(col("device_id").eq(device_id.as_str()))
        .first()
        .await
        .ok()
        .flatten();

    let (admin_user, admin_pass) = resolve_gw_credentials(gw_row.as_ref(), &runtime);
    let seq = NEXT_CMD_SEQ.fetch_add(1, Ordering::Relaxed);
    let payload_json = build_signed_command_json(&admin_user, &admin_pass, cmd_kind, seq);

    let key = GatewayKey::new(prefix.clone(), device_id.clone());
    let ack_rx = runtime.cmd_acks.register(key.clone(), seq);

    if let Err(err) = runtime
        .supervisor
        .send_command(OutboundMqttCommand {
            prefix: prefix.clone(),
            device_id: device_id.clone(),
            payload_json,
        })
        .await
    {
        runtime.cmd_acks.cancel(&key, seq);
        return Ok((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "ok": false, "message": err })),
        ));
    }

    let wait_res = tokio::time::timeout(Duration::from_secs(5), ack_rx).await;
    match wait_res {
        Ok(Ok(ack)) => {
            runtime.broadcaster.push_toast(
                if ack.code == 0 { "success" } else { "warn" },
                &format!(
                    "{} {} ack ({}, code={})",
                    key.composite(),
                    cmd_kind.as_str(),
                    ack.res,
                    ack.code
                ),
            );
            record_audit(
                Some(&user),
                "gateway.command",
                "gateway",
                key.composite().as_str(),
                json!({ "cmd": cmd_kind.as_str(), "seq": seq, "code": ack.code, "res": ack.res }),
                Some(body.request().headers()),
            )
            .await;
            Ok((
                StatusCode::OK,
                Json(
                    json!({ "ok": ack.code == 0, "seq": ack.seq, "code": ack.code, "res": ack.res }),
                ),
            ))
        }
        Ok(Err(_)) | Err(_) => {
            runtime.cmd_acks.cancel(&key, seq);
            record_audit(
                Some(&user),
                "gateway.command_timeout",
                "gateway",
                key.composite().as_str(),
                json!({ "cmd": cmd_kind.as_str(), "seq": seq }),
                Some(body.request().headers()),
            )
            .await;
            Ok((
                StatusCode::GATEWAY_TIMEOUT,
                Json(
                    json!({ "ok": false, "seq": seq, "message": "Gateway response timed out (5s)" }),
                ),
            ))
        }
    }
}

pub async fn update_alias(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<i64>,
    headers: HeaderMap,
    runtime: Inject<Arc<TelemetryRuntime>>,
    Valid(form): Valid<AliasForm>,
) -> laravel::Result<Redirect> {
    user.authorize(FleetPolicy::manage_gateways, ()).await?;

    let gw: Gateway = Gateway::query()
        .filter(col("id").eq(id))
        .first()
        .await?
        .or_abort(404)?;

    let alias_clean = form.alias.trim().to_owned();
    let zone_clean = form.zone.trim().to_owned();

    db::query!("UPDATE gateways SET alias = {alias_clean}, zone = {zone_clean} WHERE id = {id}")
        .update()
        .await?;

    if let (Some(u), Some(p)) = (&form.gateway_admin_user, &form.gateway_admin_pass)
        && !u.trim().is_empty()
        && !p.trim().is_empty()
    {
        let u_enc = runtime.crypto.encrypt(u.trim()).unwrap_or_default();
        let p_enc = runtime.crypto.encrypt(p.trim()).unwrap_or_default();
        db::query!(
            "UPDATE gateways SET gateway_admin_user_enc = {u_enc}, gateway_admin_pass_enc = {p_enc} WHERE id = {id}"
        )
        .update()
        .await?;
    }

    if let (Ok(pfx), Ok(dev_id)) = (
        TopicPrefix::parse(&gw.topic_prefix),
        GatewayId::parse(&gw.device_id),
    ) {
        let key = GatewayKey::new(pfx, dev_id);
        runtime
            .fleet
            .set_db_id(&key, id, Some(&alias_clean), Some(&zone_clean));
    }

    record_audit(
        Some(&user),
        "gateway.updated",
        "gateway",
        &format!("{}/{}", gw.topic_prefix, gw.device_id),
        json!({ "alias": alias_clean, "zone": zone_clean }),
        Some(&headers),
    )
    .await;

    Ok(Redirect::to("/"))
}

fn resolve_gw_credentials(gw: Option<&Gateway>, runtime: &TelemetryRuntime) -> (String, String) {
    let user = gw
        .and_then(|g| g.gateway_admin_user_enc.as_deref())
        .and_then(|c| runtime.crypto.decrypt(c).ok())
        .map(|s| s.expose_secret().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "admin".to_owned());

    let pass = gw
        .and_then(|g| g.gateway_admin_pass_enc.as_deref())
        .and_then(|c| runtime.crypto.decrypt(c).ok())
        .map(|s| s.expose_secret().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "cubeacon".to_owned());

    (user, pass)
}
