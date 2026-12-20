use crate::config::{AppConfig, DbConnectionKind};
use crate::http::handlers::app_fail;
use crate::http::handlers::brokers::broker_to_runtime_config;
use crate::http::middleware::https_redirect::HttpsRedirectMiddleware;
use crate::http::middleware::security_headers::SecurityHeadersMiddleware;
use crate::models::{Gateway, MqttBroker, User, UserRole};
use crate::routes;
use crate::security::crypto_box::CryptoBox;
use crate::security::topic_guard::ReaderTopicPolicy;
use crate::telemetry::aggregator::{TelemetryAggregator, spawn_aggregator_loop};
use crate::telemetry::broadcaster::TelemetryBroadcaster;
use crate::telemetry::filter_engine::ActiveFilterRules;
use crate::telemetry::gateway_fleet::{GatewayDiscoveryUpdate, GatewayFleet};
use crate::telemetry::reader::ReaderTelemetryState;
use crate::telemetry::reader::aggregator::spawn_reader_aggregator_loop;
use crate::telemetry::registry::BeaconRegistry;
use crate::telemetry::ssr_renderer::SsrPartialEngine;
use crate::telemetry::supervisor::MqttSupervisor;
use crate::telemetry::types::{GatewayId, GatewayKey, TopicPrefix};
use crate::telemetry::workers::{CommandAckRegistry, WorkerPool};
use laravel::Application;
use laravel::db::{self, col};
use laravel::foundation::ApplicationBuilder;
use laravel::model::create;
use laravel::time::Timestamp;
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::mpsc;
use tokio::time::{Duration, interval};

laravel::db::migrations!(fn migrations = "database/migrations");

pub struct TelemetryRuntime {
    pub config: AppConfig,
    pub crypto: CryptoBox,
    pub fleet: Arc<GatewayFleet>,
    pub registry: Arc<BeaconRegistry>,
    pub filter_rules: Arc<RwLock<ActiveFilterRules>>,
    pub cmd_acks: Arc<CommandAckRegistry>,
    pub allowed_prefixes: Arc<RwLock<Vec<TopicPrefix>>>,
    pub reader_policy: Arc<RwLock<ReaderTopicPolicy>>,
    pub worker_pool: Arc<WorkerPool>,
    pub aggregator: Arc<TelemetryAggregator>,
    pub supervisor: Arc<MqttSupervisor>,
    pub ssr: Arc<SsrPartialEngine>,
    pub broadcaster: Arc<TelemetryBroadcaster>,
    pub reader: Arc<ReaderTelemetryState>,
    sync_rx: Mutex<Option<mpsc::Receiver<GatewayDiscoveryUpdate>>>,
    background_started: AtomicBool,
}

impl TelemetryRuntime {
    pub fn build(config: AppConfig) -> laravel::Result<Arc<Self>> {
        let crypto =
            CryptoBox::from_app_key(&config.app_key).map_err(|e| app_fail(e.to_string()))?;
        let (sync_tx, sync_rx) = mpsc::channel::<GatewayDiscoveryUpdate>(512);
        let fleet = Arc::new(GatewayFleet::new(
            config.telemetry_max_gateways,
            config.telemetry_gateway_rate_limit_pps,
            sync_tx,
        ));
        let registry = Arc::new(BeaconRegistry::new(config.telemetry_max_unique_devices));
        let filter_rules = Arc::new(RwLock::new(config.default_filter.clone()));
        let cmd_acks = Arc::new(CommandAckRegistry::default());
        let allowed_prefixes = Arc::new(RwLock::new(config.mqtt_topic_prefixes.clone()));
        let reader_policy = Arc::new(RwLock::new(config.reader_topic_policy()));
        let views_path = views_dir_path();
        let reader = ReaderTelemetryState::build(&config, &views_path);
        let worker_pool = WorkerPool::new(
            config.telemetry_worker_shards,
            config.telemetry_channel_capacity,
            Arc::clone(&allowed_prefixes),
            Arc::clone(&reader_policy),
            Arc::clone(&fleet),
            Arc::clone(&registry),
            Arc::clone(&filter_rules),
            Arc::clone(&cmd_acks),
            Arc::clone(&reader),
        );
        let aggregator = Arc::new(TelemetryAggregator::new());
        let supervisor = MqttSupervisor::new(
            Arc::clone(&worker_pool),
            Arc::clone(&allowed_prefixes),
            Arc::clone(&aggregator),
            config.mqtt_on_demand,
            std::time::Duration::from_secs(config.mqtt_idle_disconnect_sec),
        );
        let ssr = Arc::new(SsrPartialEngine::new(views_path));
        let broadcaster = Arc::new(TelemetryBroadcaster::new(
            config.telemetry_ws_tick_min_ms,
            config.telemetry_ws_tick_max_ms,
            config.telemetry_ws_max_conn_per_user,
            Arc::clone(&supervisor),
        ));

        let rt = Arc::new(Self {
            config,
            crypto,
            fleet,
            registry,
            filter_rules,
            cmd_acks,
            allowed_prefixes,
            reader_policy,
            worker_pool,
            aggregator,
            supervisor,
            ssr,
            broadcaster,
            reader,
            sync_rx: Mutex::new(Some(sync_rx)),
            background_started: AtomicBool::new(false),
        });
        if tokio::runtime::Handle::try_current().is_ok() {
            rt.worker_pool.start();
            rt.supervisor.start();
        }
        Ok(rt)
    }
}

pub fn ensure_sqlite_parent(cfg: &AppConfig) {
    if cfg.db_connection == DbConnectionKind::Sqlite
        && let Some(parent) = cfg.db_sqlite_path.parent()
    {
        let _ = std::fs::create_dir_all(parent);
    }
}

pub fn configure_app(
    cfg: &AppConfig,
    start_telemetry: bool,
) -> laravel::Result<ApplicationBuilder> {
    ensure_sqlite_parent(cfg);
    let runtime = TelemetryRuntime::build(cfg.clone())?;
    let runtime_svc = Arc::clone(&runtime);
    let runtime_boot = Arc::clone(&runtime);

    let csp_enabled = cfg.csp_enabled;
    let hsts_enabled = cfg.server_tls_enabled || cfg.force_https;
    let hsts_max_age = cfg.hsts_max_age;
    let force_https = cfg.force_https;
    let app_url = cfg.app_url.clone();
    let trusted_proxies = cfg.trusted_proxies.clone();

    let envs = vec![
        ("SERVER_HOST", cfg.app_host.clone()),
        ("SERVER_PORT", cfg.app_port.to_string()),
        ("DATABASE_URL", cfg.effective_database_url()),
        ("SESSION_COOKIE", cfg.session_cookie_name.clone()),
        ("SESSION_LIFETIME", cfg.session_ttl_minutes.to_string()),
        (
            "SESSION_SECURE_COOKIE",
            if cfg.session_secure_cookie {
                "true"
            } else {
                "false"
            }
            .to_owned(),
        ),
        ("SESSION_SAME_SITE", cfg.session_same_site.clone()),
    ];

    let asset_ver = compute_asset_version();

    Ok(Application::configure()
        .with_envs(envs)
        .with_migrations(migrations())
        .with_views(move |views, _| {
            views.share("asset_ver", asset_ver);
        })
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<User>>();
            auth.discover("app");
        })
        .with_middleware(move |middleware, _| {
            if let Err(err) = middleware.try_trust_proxies(&trusted_proxies) {
                tracing::warn!(error = %err, "invalid TRUSTED_PROXIES entry; proxy headers untrusted");
            }
            middleware.web(move |web| {
                web.prepend(HttpsRedirectMiddleware {
                    enabled: force_https,
                    target_origin: app_url.clone(),
                });
                web.append(SecurityHeadersMiddleware {
                    csp_enabled,
                    hsts_enabled,
                    hsts_max_age,
                });
            });
        })
        .with_services(move |services| {
            services.instance(Arc::clone(&runtime_svc));
        })
        .with_routing(|routing, _| {
            routing.web(routes::web::routes).health("/up");
        })
        .booted(move |_app| {
            let rt = Arc::clone(&runtime_boot);
            async move {
                bootstrap_runtime(&rt, start_telemetry).await;
                Ok(())
            }
        }))
}

async fn bootstrap_runtime(runtime: &Arc<TelemetryRuntime>, start_telemetry: bool) {
    if User::query().count().await.is_err() {
        return;
    }

    seed_default_admin(&runtime.config).await;
    seed_default_broker(runtime).await;
    hydrate_fleet_aliases(runtime).await;

    if start_telemetry && !runtime.background_started.swap(true, Ordering::AcqRel) {
        runtime.worker_pool.start();
        runtime.supervisor.start();

        spawn_aggregator_loop(
            Arc::clone(&runtime.fleet),
            Arc::clone(&runtime.registry),
            Arc::clone(&runtime.aggregator),
            runtime.config.telemetry_hb_stale_multiplier,
            runtime.config.telemetry_beacon_stale_ttl_sec,
        );
        spawn_reader_aggregator_loop(Arc::clone(&runtime.reader));

        if let Some(rx) = runtime.sync_rx.lock().take() {
            spawn_gateway_db_sync(rx, Arc::clone(&runtime.fleet));
        }

        if let Ok(Some(active)) = MqttBroker::query()
            .filter(col("is_active").eq(true))
            .first()
            .await
        {
            let broker_cfg = broker_to_runtime_config(&active, runtime);
            runtime.supervisor.activate(Some(broker_cfg)).await;
        }
    }
}

async fn seed_default_admin(cfg: &AppConfig) {
    if User::query().count().await.unwrap_or(0) > 0 {
        return;
    }
    let Ok(hash) = laravel::hash::make(&cfg.admin_default_password).await else {
        tracing::error!("failed to hash default admin password");
        return;
    };
    let _ = create!(User {
        name: cfg.admin_default_name.clone(),
        email: cfg.admin_default_email.to_ascii_lowercase(),
        email_verified_at: Some(Timestamp::now()),
        password: hash,
        role: UserRole::Admin,
    })
    .await;
}

async fn seed_default_broker(runtime: &TelemetryRuntime) {
    if MqttBroker::query().count().await.unwrap_or(0) > 0 {
        return;
    }
    let cfg = &runtime.config;
    let enc_str = |raw: &str| -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else {
            runtime.crypto.encrypt(trimmed).ok()
        }
    };
    let enc_file = |path: &Option<std::path::PathBuf>| -> Option<String> {
        let p = path.as_ref()?;
        let pem = std::fs::read_to_string(p).ok()?;
        enc_str(&pem)
    };
    let prefixes_json = serde_json::json!(
        cfg.mqtt_topic_prefixes
            .iter()
            .map(|p| p.as_str())
            .collect::<Vec<_>>()
    );

    let _ = create!(MqttBroker {
        name: cfg.mqtt_broker_name.clone(),
        scheme: cfg.mqtt_scheme.as_str().to_owned(),
        host: cfg.mqtt_host.clone(),
        port: i32::from(cfg.mqtt_port),
        topic_prefixes: prefixes_json,
        username: (!cfg.mqtt_username.trim().is_empty()).then(|| cfg.mqtt_username.clone()),
        password_enc: enc_str(&cfg.mqtt_password),
        tls_verify: cfg.mqtt_tls_verify,
        ca_cert_pem_enc: enc_file(&cfg.mqtt_tls_ca_cert_path),
        client_cert_pem_enc: enc_file(&cfg.mqtt_tls_client_cert_path),
        client_key_pem_enc: enc_file(&cfg.mqtt_tls_client_key_path),
        keepalive_sec: i32::from(cfg.mqtt_keepalive_sec),
        is_active: cfg.mqtt_enabled,
    })
    .await;
}

async fn hydrate_fleet_aliases(runtime: &TelemetryRuntime) {
    let Ok(rows) = Gateway::query().limit(512).get().await else {
        return;
    };
    for gw in rows {
        if let (Ok(pfx), Ok(dev)) = (
            TopicPrefix::parse(&gw.topic_prefix),
            GatewayId::parse(&gw.device_id),
        ) {
            let key = GatewayKey::new(pfx, dev);
            runtime
                .fleet
                .set_db_id(&key, gw.id, Some(&gw.alias), Some(&gw.zone));
        }
    }
}

fn spawn_gateway_db_sync(mut rx: mpsc::Receiver<GatewayDiscoveryUpdate>, fleet: Arc<GatewayFleet>) {
    laravel::task::spawn(async move {
        let mut pending: HashMap<GatewayKey, GatewayDiscoveryUpdate> = HashMap::new();
        let mut flush_tick = interval(Duration::from_secs(10));
        loop {
            tokio::select! {
                maybe_upd = rx.recv() => {
                    let Some(upd) = maybe_upd else { break; };
                    pending.insert(upd.key.clone(), upd);
                }
                _ = flush_tick.tick() => {
                    if pending.is_empty() {
                        continue;
                    }
                    let batch: Vec<GatewayDiscoveryUpdate> = pending.drain().map(|(_, v)| v).collect();
                    flush_gateway_updates(batch, &fleet).await;
                }
            }
        }
    });
}

async fn flush_gateway_updates(batch: Vec<GatewayDiscoveryUpdate>, fleet: &GatewayFleet) {
    let active_broker_id = MqttBroker::query()
        .filter(col("is_active").eq(true))
        .first()
        .await
        .ok()
        .flatten()
        .map(|b| b.id)
        .unwrap_or(1);

    for upd in batch {
        let existing = Gateway::query()
            .filter(col("topic_prefix").eq(upd.key.prefix.as_str()))
            .filter(col("device_id").eq(upd.key.device_id.as_str()))
            .first()
            .await
            .ok()
            .flatten();

        if let Some(row) = existing {
            let status_str = upd.status.as_str().to_owned();
            let row_id = row.id;
            let model = upd.model;
            let mode = upd.mode;
            let ip_wlan = upd.ip_wlan;
            let ip_eth = upd.ip_eth;
            let firm_ver = upd.firm_ver;
            let ui_ver = upd.ui_ver;
            let dev_ver = upd.dev_ver;
            let _ = db::query!(
                "UPDATE gateways SET status = {status_str}, model = COALESCE({model}, model), uplink_mode = COALESCE({mode}, uplink_mode), ip_wlan = COALESCE({ip_wlan}, ip_wlan), ip_eth = COALESCE({ip_eth}, ip_eth), firm_ver = COALESCE({firm_ver}, firm_ver), ui_ver = COALESCE({ui_ver}, ui_ver), dev_ver = COALESCE({dev_ver}, dev_ver) WHERE id = {row_id}"
            )
            .update()
            .await;
            fleet.set_db_id(&upd.key, row.id, None, None);
        } else if let Ok(created) = create!(Gateway {
            mqtt_broker_id: active_broker_id,
            topic_prefix: upd.key.prefix.to_string(),
            device_id: upd.key.device_id.to_string(),
            model: upd.model,
            uplink_mode: upd.mode,
            ip_wlan: upd.ip_wlan,
            ip_eth: upd.ip_eth,
            firm_ver: upd.firm_ver,
            ui_ver: upd.ui_ver,
            dev_ver: upd.dev_ver,
            status: upd.status.as_str().to_owned(),
        })
        .await
        {
            fleet.set_db_id(&upd.key, created.id, None, None);
        }
    }
}

fn compute_asset_version() -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for chunk in [
        include_bytes!("../public/build/app.css").as_slice(),
        include_bytes!("../public/build/app.js").as_slice(),
    ] {
        for &b in chunk {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("{:012x}", hash & 0xffff_ffff_ffff)
}

fn views_dir_path() -> std::path::PathBuf {
    let local = Path::new("resources/views");
    if local.exists() {
        return local.to_path_buf();
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/views")
}
