use crate::config::MqttScheme;
use crate::security::ssrf::{SsrfPolicy, verify_broker_endpoint};
use crate::security::topic_guard::{ReaderTopicPolicy, build_cmd_topic, build_subscriptions};
use crate::telemetry::aggregator::TelemetryAggregator;
use crate::telemetry::gateway_fleet::current_epoch_ms;
use crate::telemetry::types::{GatewayId, TopicPrefix};
use crate::telemetry::workers::{RawMqttPacket, WorkerPool};
use rumqttc::{AsyncClient, Event, Incoming, MqttOptions, QoS, Transport};
use secrecy::{ExposeSecret, SecretString};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Clone, Debug)]
pub struct BrokerRuntimeConfig {
    pub broker_id: i64,
    pub name: String,
    pub scheme: MqttScheme,
    pub host: String,
    pub port: u16,
    pub prefixes: Vec<TopicPrefix>,
    pub username: Option<SecretString>,
    pub password: Option<SecretString>,
    pub tls_verify: bool,
    pub ca_cert_pem: Option<SecretString>,
    pub client_cert_pem: Option<SecretString>,
    pub client_key_pem: Option<SecretString>,
    pub keepalive_sec: u16,
    pub clean_session: bool,
    pub client_id_prefix: String,
    pub max_packet_bytes: usize,
    pub qos: u8,
    pub reconnect_min_ms: u64,
    pub reconnect_max_ms: u64,
    pub allow_localhost: bool,
    pub reader_policy: ReaderTopicPolicy,
}

#[derive(Clone, Debug)]
pub struct OutboundMqttCommand {
    pub prefix: TopicPrefix,
    pub device_id: GatewayId,
    pub payload_json: String,
}

pub async fn run_mqtt_session(
    cfg: BrokerRuntimeConfig,
    pool: Arc<WorkerPool>,
    aggregator: Arc<TelemetryAggregator>,
    mut cmd_rx: mpsc::Receiver<OutboundMqttCommand>,
    mut shutdown_rx: tokio::sync::watch::Receiver<bool>,
) {
    let label = format!("{}://{}:{}", cfg.scheme.as_str(), cfg.host, cfg.port);
    let mut backoff_ms = cfg.reconnect_min_ms.max(500);

    loop {
        if *shutdown_rx.borrow() {
            aggregator.set_broker_status(false, "Disconnected");
            return;
        }

        // Enforce DNS + CIDR SSRF validation immediately prior to every TCP dial.
        let policy = SsrfPolicy::from_allow_localhost(cfg.allow_localhost);
        if let Err(err) = verify_broker_endpoint(&cfg.host, cfg.port, &policy).await {
            tracing::warn!(host = %cfg.host, error = %err, "mqtt endpoint blocked by ssrf policy");
            aggregator.set_broker_status(false, &format!("Blocked ({label})"));
            if wait_or_shutdown(&mut shutdown_rx, backoff_ms).await {
                return;
            }
            backoff_ms = (backoff_ms * 2).min(cfg.reconnect_max_ms.max(backoff_ms));
            continue;
        }

        let options = match build_mqtt_options(&cfg) {
            Ok(opt) => opt,
            Err(err) => {
                tracing::error!(error = %err, "invalid mqtt client tls configuration");
                aggregator.set_broker_status(false, &format!("TLS Error ({label})"));
                if wait_or_shutdown(&mut shutdown_rx, backoff_ms).await {
                    return;
                }
                continue;
            }
        };

        let (client, mut eventloop) = AsyncClient::new(options, 512);
        let sub_qos = if cfg.qos == 0 {
            QoS::AtMostOnce
        } else {
            QoS::AtLeastOnce
        };
        let subs = build_subscriptions(&cfg.prefixes, &cfg.reader_policy);

        let mut connected = false;
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    let _ = client.disconnect().await;
                    aggregator.set_broker_status(false, "Disconnected");
                    return;
                }
                Some(cmd) = cmd_rx.recv() => {
                    if connected {
                        let topic = build_cmd_topic(&cmd.prefix, &cmd.device_id);
                        let _ = client
                            .publish(topic, QoS::AtLeastOnce, false, cmd.payload_json)
                            .await;
                    }
                }
                ev = eventloop.poll() => {
                    match ev {
                        Ok(Event::Incoming(Incoming::ConnAck(_))) => {
                            connected = true;
                            backoff_ms = cfg.reconnect_min_ms.max(500);
                            aggregator.set_broker_status(true, &label);
                            for topic in &subs {
                                let _ = client.subscribe(topic, sub_qos).await;
                            }
                        }
                        Ok(Event::Incoming(Incoming::Publish(p))) => {
                            // Zero-copy move of reference-counted Bytes into sharded MPMC worker pool.
                            pool.dispatch(RawMqttPacket {
                                topic: p.topic,
                                payload: p.payload,
                                received_ms: current_epoch_ms(),
                            });
                        }
                        Ok(_) => {}
                        Err(err) => {
                            if connected {
                                tracing::warn!(error = %err, "mqtt connection lost");
                            }
                            aggregator.set_broker_status(false, &format!("Reconnecting ({label})"));
                            break;
                        }
                    }
                }
            }
        }

        if wait_or_shutdown(&mut shutdown_rx, backoff_ms).await {
            return;
        }
        backoff_ms = (backoff_ms * 2).min(cfg.reconnect_max_ms.max(backoff_ms));
    }
}

fn build_mqtt_options(cfg: &BrokerRuntimeConfig) -> Result<MqttOptions, String> {
    let client_id = format!("{}_{}", cfg.client_id_prefix, std::process::id());
    let mut opts = MqttOptions::new(client_id, &cfg.host, cfg.port);
    opts.set_keep_alive(Duration::from_secs(u64::from(cfg.keepalive_sec.max(5))));
    opts.set_clean_session(cfg.clean_session);
    opts.set_max_packet_size(
        cfg.max_packet_bytes.max(1024),
        cfg.max_packet_bytes.max(1024),
    );

    if let (Some(u), Some(p)) = (&cfg.username, &cfg.password) {
        let user = u.expose_secret();
        if !user.is_empty() {
            opts.set_credentials(user, p.expose_secret());
        }
    }

    if cfg.scheme == MqttScheme::Mqtts {
        let client_auth = match (&cfg.client_cert_pem, &cfg.client_key_pem) {
            (Some(c), Some(k))
                if !c.expose_secret().trim().is_empty() && !k.expose_secret().trim().is_empty() =>
            {
                Some((
                    c.expose_secret().as_bytes().to_vec(),
                    k.expose_secret().as_bytes().to_vec(),
                ))
            }
            _ => None,
        };

        let ca_pem = cfg
            .ca_cert_pem
            .as_ref()
            .map(|ca| ca.expose_secret().trim())
            .filter(|s| !s.is_empty());

        let transport = match (ca_pem, client_auth) {
            (Some(ca), auth) => Transport::tls(ca.as_bytes().to_vec(), auth, None),
            (None, Some(_auth)) => {
                return Err(if cfg.tls_verify {
                    "mTLS requires custom CA certificate PEM".to_owned()
                } else {
                    "TLS verification cannot be disabled in enterprise mode".to_owned()
                });
            }
            (None, None) => {
                if !cfg.tls_verify {
                    return Err("MQTT_TLS_VERIFY=false is prohibited without custom CA".to_owned());
                }
                Transport::tls_with_default_config()
            }
        };
        opts.set_transport(transport);
    }

    Ok(opts)
}

async fn wait_or_shutdown(shutdown_rx: &mut tokio::sync::watch::Receiver<bool>, ms: u64) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_millis(ms)) => false,
        _ = shutdown_rx.changed() => *shutdown_rx.borrow(),
    }
}
