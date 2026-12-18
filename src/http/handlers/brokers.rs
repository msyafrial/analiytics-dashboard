use crate::app::TelemetryRuntime;
use crate::config::MqttScheme;
use crate::http::handlers::{app_fail, record_audit};
use crate::models::{FleetPolicy, MqttBroker, User};
use crate::security::ssrf::{SsrfPolicy, verify_broker_endpoint};
use crate::telemetry::mqtt_client::BrokerRuntimeConfig;
use crate::telemetry::types::TopicPrefix;
use laravel::auth::Authenticated;
use laravel::container::Inject;
use laravel::db::{self, col};
use laravel::http::{HeaderMap, Json, Redirect, StatusCode};
use laravel::model::create;
use laravel::prelude::*;
use laravel::view::{View, view};
use secrecy::SecretString;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;

#[laravel::input]
#[validate(authenticated)]
pub struct StoreBrokerForm {
    #[validate(required, max_length(120))]
    pub name: String,
    #[validate(required)]
    pub scheme: String,
    #[validate(required, max_length(255))]
    pub host: String,
    #[validate(required)]
    pub port: i32,
    #[validate(required, max_length(255))]
    pub topic_prefixes: String,
    pub username: Option<String>,
    pub password: Option<String>,
    #[serde(default)]
    pub tls_verify: bool,
    pub ca_cert_pem: Option<String>,
    pub client_cert_pem: Option<String>,
    pub client_key_pem: Option<String>,
    pub keepalive_sec: Option<i32>,
}

pub async fn index(
    Authenticated(user): Authenticated<User>,
    runtime: Inject<Arc<TelemetryRuntime>>,
) -> laravel::Result<View> {
    user.authorize(FleetPolicy::manage_brokers, ()).await?;

    let rows = MqttBroker::query()
        .oldest(MqttBroker::id)
        .get()
        .await
        .unwrap_or_default();

    let brokers: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|b| {
            let prefixes = parse_prefix_json(&b.topic_prefixes)
                .into_iter()
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join(",");
            json!({
                "id": b.id,
                "name": b.name,
                "scheme": b.scheme,
                "host": b.host,
                "port": b.port,
                "prefixes": prefixes,
                "username": b.username.unwrap_or_default(),
                "tls_verify": b.tls_verify,
                "keepalive_sec": b.keepalive_sec,
                "is_active": b.is_active,
                "has_password": b.password_enc.as_ref().is_some_and(|s| !s.is_empty()),
                "has_ca": b.ca_cert_pem_enc.as_ref().is_some_and(|s| !s.is_empty()),
            })
        })
        .collect();

    Ok(view(
        "brokers.index",
        data! {
            page_title => "MQTT Brokers",
            active_nav => "brokers",
            user_name => &user.name,
            user_role => user.role.as_str(),
            is_admin => user.role.is_admin(),
            brokers => brokers,
            broker_connected => runtime.aggregator.is_broker_connected(),
            broker_label => runtime.aggregator.broker_label(),
        },
    ))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    headers: HeaderMap,
    runtime: Inject<Arc<TelemetryRuntime>>,
    Valid(form): Valid<StoreBrokerForm>,
) -> laravel::Result<Redirect> {
    user.authorize(FleetPolicy::manage_brokers, ()).await?;

    let scheme = match form.scheme.trim().to_ascii_lowercase().as_str() {
        "mqtt" => "mqtt",
        "mqtts" => "mqtts",
        _ => return Err(app_fail("unsupported mqtt scheme")),
    };
    let port_u16 =
        u16::try_from(form.port).map_err(|_| app_fail("port must be between 1 and 65535"))?;

    let policy = SsrfPolicy::from_allow_localhost(runtime.config.mqtt_allow_localhost);
    verify_broker_endpoint(&form.host, port_u16, &policy)
        .await
        .map_err(|e| app_fail(e.to_string()))?;

    let prefixes = parse_prefix_list(&form.topic_prefixes);
    if prefixes.is_empty() {
        return Err(app_fail("at least one valid topic prefix required"));
    }
    let prefixes_json = serde_json::json!(prefixes.iter().map(|p| p.as_str()).collect::<Vec<_>>());

    let enc_opt = |raw: &Option<String>| -> Option<String> {
        raw.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|plain| runtime.crypto.encrypt(plain).ok())
    };

    let created = create!(MqttBroker {
        name: form.name.trim().to_owned(),
        scheme: scheme.to_owned(),
        host: form.host.trim().to_owned(),
        port: i32::from(port_u16),
        topic_prefixes: prefixes_json,
        username: form
            .username
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        password_enc: enc_opt(&form.password),
        tls_verify: form.tls_verify || scheme == "mqtts",
        ca_cert_pem_enc: enc_opt(&form.ca_cert_pem),
        client_cert_pem_enc: enc_opt(&form.client_cert_pem),
        client_key_pem_enc: enc_opt(&form.client_key_pem),
        keepalive_sec: form.keepalive_sec.unwrap_or(30).clamp(5, 300),
        is_active: false,
    })
    .await?;

    record_audit(
        Some(&user),
        "broker.created",
        "mqtt_broker",
        &created.id.to_string(),
        json!({ "name": created.name, "scheme": scheme, "host": created.host, "port": created.port }),
        Some(&headers),
    )
    .await;

    Ok(Redirect::to("/brokers"))
}

pub async fn activate(
    Authenticated(user): Authenticated<User>,
    Params(broker_id): Params<i64>,
    headers: HeaderMap,
    runtime: Inject<Arc<TelemetryRuntime>>,
) -> laravel::Result<Redirect> {
    user.authorize(FleetPolicy::manage_brokers, ()).await?;

    let broker: MqttBroker = MqttBroker::query()
        .filter(col("id").eq(broker_id))
        .first()
        .await?
        .or_abort(404)?;

    let policy = SsrfPolicy::from_allow_localhost(runtime.config.mqtt_allow_localhost);
    let port_u16 =
        u16::try_from(broker.port).map_err(|_| app_fail("invalid stored broker port"))?;
    verify_broker_endpoint(&broker.host, port_u16, &policy)
        .await
        .map_err(|e| app_fail(e.to_string()))?;

    db::transaction(async |_| {
        db::query!("UPDATE mqtt_brokers SET is_active = false")
            .update()
            .await?;
        db::query!("UPDATE mqtt_brokers SET is_active = true WHERE id = {broker_id}")
            .update()
            .await?;
        Ok(())
    })
    .await?;

    let cfg = broker_to_runtime_config(&broker, &runtime);
    runtime.supervisor.activate(Some(cfg)).await;
    runtime.broadcaster.push_toast(
        "info",
        &format!("Active MQTT profile switched to {}", broker.name),
    );

    record_audit(
        Some(&user),
        "broker.activated",
        "mqtt_broker",
        &broker_id.to_string(),
        json!({ "name": broker.name, "host": broker.host, "port": broker.port }),
        Some(&headers),
    )
    .await;

    Ok(Redirect::to("/brokers"))
}

pub async fn test_connection(
    Authenticated(user): Authenticated<User>,
    Params(broker_id): Params<i64>,
    runtime: Inject<Arc<TelemetryRuntime>>,
) -> laravel::Result<(StatusCode, Json<serde_json::Value>)> {
    user.authorize(FleetPolicy::manage_brokers, ()).await?;

    let Some(broker) = MqttBroker::query()
        .filter(col("id").eq(broker_id))
        .first()
        .await?
    else {
        return Ok((
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "message": "Broker not found" })),
        ));
    };

    let policy = SsrfPolicy::from_allow_localhost(runtime.config.mqtt_allow_localhost);
    let Ok(port_u16) = u16::try_from(broker.port) else {
        return Ok((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "ok": false, "message": "Invalid port" })),
        ));
    };

    let verified = match verify_broker_endpoint(&broker.host, port_u16, &policy).await {
        Ok(v) => v,
        Err(err) => {
            return Ok((
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({ "ok": false, "message": err.to_string() })),
            ));
        }
    };

    let tcp_res =
        tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(verified.addr)).await;
    match tcp_res {
        Ok(Ok(_stream)) => Ok((
            StatusCode::OK,
            Json(json!({ "ok": true, "message": format!("TCP handshake OK ({})", verified.addr) })),
        )),
        Ok(Err(err)) => Ok((
            StatusCode::BAD_GATEWAY,
            Json(json!({ "ok": false, "message": format!("TCP failed: {err}") })),
        )),
        Err(_) => Ok((
            StatusCode::GATEWAY_TIMEOUT,
            Json(json!({ "ok": false, "message": "Connection timed out after 3s" })),
        )),
    }
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Params(broker_id): Params<i64>,
    headers: HeaderMap,
) -> laravel::Result<Redirect> {
    user.authorize(FleetPolicy::manage_brokers, ()).await?;

    if let Some(broker) = MqttBroker::query()
        .filter(col("id").eq(broker_id))
        .first()
        .await?
    {
        if broker.is_active {
            return Err(app_fail("cannot delete active broker profile"));
        }
        db::query!("DELETE FROM mqtt_brokers WHERE id = {broker_id}")
            .delete()
            .await?;
        record_audit(
            Some(&user),
            "broker.deleted",
            "mqtt_broker",
            &broker_id.to_string(),
            json!({ "name": broker.name }),
            Some(&headers),
        )
        .await;
    }

    Ok(Redirect::to("/brokers"))
}

pub fn broker_to_runtime_config(
    broker: &MqttBroker,
    runtime: &TelemetryRuntime,
) -> BrokerRuntimeConfig {
    let dec = |enc: &Option<String>| -> Option<SecretString> {
        enc.as_deref()
            .filter(|s| !s.trim().is_empty())
            .and_then(|cipher| runtime.crypto.decrypt(cipher).ok())
    };
    let prefixes = {
        let parsed = parse_prefix_json(&broker.topic_prefixes);
        if parsed.is_empty() {
            runtime.config.mqtt_topic_prefixes.clone()
        } else {
            parsed
        }
    };
    let scheme = if broker.scheme.eq_ignore_ascii_case("mqtts") {
        MqttScheme::Mqtts
    } else {
        MqttScheme::Mqtt
    };
    let port = u16::try_from(broker.port).unwrap_or(1883);

    BrokerRuntimeConfig {
        broker_id: broker.id,
        name: broker.name.clone(),
        scheme,
        host: broker.host.clone(),
        port,
        prefixes,
        username: broker.username.clone().map(SecretString::from),
        password: dec(&broker.password_enc),
        tls_verify: broker.tls_verify,
        ca_cert_pem: dec(&broker.ca_cert_pem_enc),
        client_cert_pem: dec(&broker.client_cert_pem_enc),
        client_key_pem: dec(&broker.client_key_pem_enc),
        keepalive_sec: u16::try_from(broker.keepalive_sec).unwrap_or(30),
        clean_session: runtime.config.mqtt_clean_session,
        client_id_prefix: runtime.config.mqtt_client_id_prefix.clone(),
        max_packet_bytes: runtime.config.mqtt_max_packet_bytes,
        qos: runtime.config.mqtt_qos,
        reconnect_min_ms: runtime.config.mqtt_reconnect_min_ms,
        reconnect_max_ms: runtime.config.mqtt_reconnect_max_ms,
        allow_localhost: runtime.config.mqtt_allow_localhost,
        reader_policy: runtime.config.reader_topic_policy(),
    }
}

pub fn parse_prefix_list(raw: &str) -> Vec<TopicPrefix> {
    raw.split(',')
        .filter_map(|s| TopicPrefix::parse(s).ok())
        .collect()
}

pub fn parse_prefix_json(val: &serde_json::Value) -> Vec<TopicPrefix> {
    val.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().and_then(|s| TopicPrefix::parse(s).ok()))
                .collect()
        })
        .unwrap_or_default()
}
