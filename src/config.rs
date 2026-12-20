use crate::security::topic_guard::ReaderTopicPolicy;
use crate::telemetry::filter_engine::ActiveFilterRules;
use crate::telemetry::types::TopicPrefix;
use std::env;
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("missing or empty required env variable: {0}")]
    Missing(&'static str),
    #[error("invalid value for {0}: {1}")]
    Invalid(&'static str, String),
    #[error("tls file missing for {0}: {1}")]
    MissingTlsFile(&'static str, String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppScheme {
    Http,
    Https,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MqttScheme {
    Mqtt,
    Mqtts,
}

impl MqttScheme {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mqtt => "mqtt",
            Self::Mqtts => "mqtts",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbConnectionKind {
    Sqlite,
    Postgres,
}

#[derive(Clone, Debug)]
pub struct AppConfig {
    pub app_name: String,
    pub app_env: String,
    pub app_key: String,
    pub app_debug: bool,
    pub app_timezone: String,
    pub app_scheme: AppScheme,
    pub app_host: String,
    pub app_port: u16,
    pub app_url: String,

    pub server_tls_enabled: bool,
    pub server_tls_cert_path: PathBuf,
    pub server_tls_key_path: PathBuf,
    pub force_https: bool,
    pub trusted_proxies: Vec<String>,
    pub hsts_max_age: u64,

    pub session_cookie_name: String,
    pub session_ttl_minutes: u64,
    pub session_secure_cookie: bool,
    pub session_same_site: String,
    pub cors_allowed_origins: Vec<String>,
    pub csp_enabled: bool,

    pub admin_default_name: String,
    pub admin_default_email: String,
    pub admin_default_password: String,

    pub db_connection: DbConnectionKind,
    pub db_sqlite_path: PathBuf,
    pub db_host: String,
    pub db_port: u16,
    pub db_database: String,
    pub db_username: String,
    pub db_password: String,
    pub db_sslmode: String,
    pub db_pool_max_connections: u32,

    pub mqtt_enabled: bool,
    pub mqtt_broker_name: String,
    pub mqtt_scheme: MqttScheme,
    pub mqtt_host: String,
    pub mqtt_port: u16,
    pub mqtt_topic_prefixes: Vec<TopicPrefix>,
    pub mqtt_username: String,
    pub mqtt_password: String,
    pub mqtt_client_id_prefix: String,
    pub mqtt_qos: u8,
    pub mqtt_keepalive_sec: u16,
    pub mqtt_clean_session: bool,
    pub mqtt_max_packet_bytes: usize,
    pub mqtt_reconnect_min_ms: u64,
    pub mqtt_reconnect_max_ms: u64,
    pub mqtt_allow_localhost: bool,
    pub mqtt_on_demand: bool,
    pub mqtt_idle_disconnect_sec: u64,
    pub mqtt_tls_verify: bool,
    pub mqtt_tls_ca_cert_path: Option<PathBuf>,
    pub mqtt_tls_client_cert_path: Option<PathBuf>,
    pub mqtt_tls_client_key_path: Option<PathBuf>,

    pub telemetry_worker_shards: usize,
    pub telemetry_channel_capacity: usize,
    pub telemetry_max_gateways: usize,
    pub telemetry_max_unique_devices: usize,
    pub telemetry_gateway_rate_limit_pps: u32,
    pub telemetry_hb_stale_multiplier: u64,
    pub telemetry_beacon_stale_ttl_sec: u64,
    pub telemetry_ws_tick_min_ms: u64,
    pub telemetry_ws_tick_max_ms: u64,
    pub telemetry_ws_max_conn_per_user: usize,
    pub default_filter: ActiveFilterRules,

    pub reader_enabled: bool,
    pub reader_data_topic_filters: Vec<String>,
    pub reader_hb_topic: String,
    pub reader_hb_stale_sec: u64,
    pub reader_beacon_stale_ttl_sec: u64,
    pub reader_max_readers: usize,
    pub reader_max_unique_devices: usize,
    pub reader_rate_limit_pps: u32,
}

impl AppConfig {
    pub fn load_from_env() -> Result<Self, ConfigError> {
        let _ = dotenvy::dotenv();
        let app_key = require_non_empty("APP_KEY")?;
        if app_key.contains("GENERATE_32_BYTE_RANDOM_KEY_HERE") {
            return Err(ConfigError::Invalid(
                "APP_KEY",
                "placeholder key rejected".to_owned(),
            ));
        }

        let app_scheme = parse_app_scheme(&env_or("APP_SCHEME", "http"))?;
        let server_tls_enabled = parse_bool("SERVER_TLS_ENABLED", false)?;
        let server_tls_cert_path =
            PathBuf::from(env_or("SERVER_TLS_CERT_PATH", "storage/certs/server.crt"));
        let server_tls_key_path =
            PathBuf::from(env_or("SERVER_TLS_KEY_PATH", "storage/certs/server.key"));
        if server_tls_enabled {
            ensure_file_exists("SERVER_TLS_CERT_PATH", &server_tls_cert_path)?;
            ensure_file_exists("SERVER_TLS_KEY_PATH", &server_tls_key_path)?;
        }

        let session_secure_cookie = match env_or("SESSION_SECURE_COOKIE", "auto")
            .to_ascii_lowercase()
            .as_str()
        {
            "auto" => app_scheme == AppScheme::Https || server_tls_enabled,
            "true" | "1" | "yes" => true,
            "false" | "0" | "no" => false,
            other => {
                return Err(ConfigError::Invalid(
                    "SESSION_SECURE_COOKIE",
                    other.to_owned(),
                ));
            }
        };

        let db_connection = match env_or("DB_CONNECTION", "sqlite")
            .to_ascii_lowercase()
            .as_str()
        {
            "sqlite" => DbConnectionKind::Sqlite,
            "postgres" | "postgresql" => DbConnectionKind::Postgres,
            other => return Err(ConfigError::Invalid("DB_CONNECTION", other.to_owned())),
        };

        let mqtt_scheme = match env_or("MQTT_SCHEME", "mqtt").to_ascii_lowercase().as_str() {
            "mqtt" => MqttScheme::Mqtt,
            "mqtts" => MqttScheme::Mqtts,
            other => return Err(ConfigError::Invalid("MQTT_SCHEME", other.to_owned())),
        };

        let mqtt_topic_prefixes = parse_prefixes(&env_or("MQTT_TOPIC_PREFIXES", "ar"))?;
        let mqtt_tls_ca_cert_path = optional_path("MQTT_TLS_CA_CERT_PATH")?;
        let mqtt_tls_client_cert_path = optional_path("MQTT_TLS_CLIENT_CERT_PATH")?;
        let mqtt_tls_client_key_path = optional_path("MQTT_TLS_CLIENT_KEY_PATH")?;

        let worker_raw: usize = parse_num("TELEMETRY_WORKER_SHARDS", 0)?;
        let shards = if worker_raw == 0 {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .clamp(2, 16)
        } else {
            worker_raw.clamp(1, 32)
        };

        let default_filter = ActiveFilterRules {
            rssi_min: parse_num("TELEMETRY_FILTER_RSSI_MIN", -100)?,
            uuid: env_or("TELEMETRY_FILTER_UUID", ""),
            majors: parse_csv_u16("TELEMETRY_FILTER_MAJORS")?,
            reject_unknown: parse_bool("TELEMETRY_FILTER_REJECT_UNKNOWN", false)?,
            max_drift_sec: parse_num("TELEMETRY_FILTER_MAX_DRIFT_SEC", 300)?,
        };

        let reader_enabled = parse_bool("RDR_ENABLED", true)?;
        let reader_data_topic_filters =
            parse_reader_filters(&env_or("RDR_DATA_TOPIC_FILTERS", "rdr/+"))?;
        let reader_hb_topic = parse_reader_hb_topic(&env_or("RDR_HB_TOPIC", "CRHC3048"))?;

        Ok(Self {
            app_name: env_or("APP_NAME", "Cubeacon Telemetry"),
            app_env: env_or("APP_ENV", "local"),
            app_key,
            app_debug: parse_bool("APP_DEBUG", false)?,
            app_timezone: env_or("APP_TIMEZONE", "UTC"),
            app_scheme,
            app_host: env_or("APP_HOST", "127.0.0.1"),
            app_port: parse_num("APP_PORT", 8000)?,
            app_url: env_or("APP_URL", "http://127.0.0.1:8000"),
            server_tls_enabled,
            server_tls_cert_path,
            server_tls_key_path,
            force_https: parse_bool("FORCE_HTTPS", false)?,
            trusted_proxies: parse_csv_strings(
                "TRUSTED_PROXIES",
                "127.0.0.1,::1,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16",
            ),
            hsts_max_age: parse_num("HSTS_MAX_AGE", 31_536_000)?,
            session_cookie_name: env_or("SESSION_COOKIE_NAME", "cubeacon_session"),
            session_ttl_minutes: parse_num("SESSION_TTL_MINUTES", 480)?,
            session_secure_cookie,
            session_same_site: env_or("SESSION_SAME_SITE", "lax"),
            cors_allowed_origins: parse_csv_strings(
                "CORS_ALLOWED_ORIGINS",
                "http://127.0.0.1:8000",
            ),
            csp_enabled: parse_bool("CSP_ENABLED", true)?,
            admin_default_name: env_or("ADMIN_DEFAULT_NAME", "Administrator"),
            admin_default_email: env_or("ADMIN_DEFAULT_EMAIL", "admin@cubeacon.local"),
            admin_default_password: env_or("ADMIN_DEFAULT_PASSWORD", "CubeaconAdmin#2026"),
            db_connection,
            db_sqlite_path: PathBuf::from(env_or(
                "DB_SQLITE_PATH",
                "storage/database/telemetry.sqlite",
            )),
            db_host: env_or("DB_HOST", "127.0.0.1"),
            db_port: parse_num("DB_PORT", 5432)?,
            db_database: env_or("DB_DATABASE", "cubeacon_analytics"),
            db_username: env_or("DB_USERNAME", "postgres"),
            db_password: env_or("DB_PASSWORD", ""),
            db_sslmode: env_or("DB_SSLMODE", "prefer"),
            db_pool_max_connections: parse_num("DB_POOL_MAX_CONNECTIONS", 16)?,
            mqtt_enabled: parse_bool("MQTT_ENABLED", true)?,
            mqtt_broker_name: env_or("MQTT_BROKER_NAME", "Primary Broker"),
            mqtt_scheme,
            mqtt_host: env_or("MQTT_HOST", "127.0.0.1"),
            mqtt_port: parse_num("MQTT_PORT", 1883)?,
            mqtt_topic_prefixes,
            mqtt_username: env_or("MQTT_USERNAME", ""),
            mqtt_password: env_or("MQTT_PASSWORD", ""),
            mqtt_client_id_prefix: env_or("MQTT_CLIENT_ID_PREFIX", "cubeacon_dash"),
            mqtt_qos: parse_num("MQTT_QOS", 1)?,
            mqtt_keepalive_sec: parse_num("MQTT_KEEPALIVE_SEC", 30)?,
            mqtt_clean_session: parse_bool("MQTT_CLEAN_SESSION", true)?,
            mqtt_max_packet_bytes: parse_num("MQTT_MAX_PACKET_BYTES", 16_384)?,
            mqtt_reconnect_min_ms: parse_num("MQTT_RECONNECT_MIN_MS", 1000)?,
            mqtt_reconnect_max_ms: parse_num("MQTT_RECONNECT_MAX_MS", 30_000)?,
            mqtt_allow_localhost: parse_bool("MQTT_ALLOW_LOCALHOST", false)?,
            mqtt_on_demand: parse_bool("MQTT_ON_DEMAND", false)?,
            mqtt_idle_disconnect_sec: parse_num("MQTT_IDLE_DISCONNECT_SEC", 1800)?.clamp(5, 86_400),
            mqtt_tls_verify: parse_bool("MQTT_TLS_VERIFY", true)?,
            mqtt_tls_ca_cert_path,
            mqtt_tls_client_cert_path,
            mqtt_tls_client_key_path,
            telemetry_worker_shards: shards,
            telemetry_channel_capacity: parse_num("TELEMETRY_CHANNEL_CAPACITY", 16_384)?,
            telemetry_max_gateways: parse_num("TELEMETRY_MAX_GATEWAYS", 1024)?,
            telemetry_max_unique_devices: parse_num("TELEMETRY_MAX_UNIQUE_DEVICES", 5000)?,
            telemetry_gateway_rate_limit_pps: parse_num("TELEMETRY_GATEWAY_RATE_LIMIT_PPS", 5000)?,
            telemetry_hb_stale_multiplier: parse_num("TELEMETRY_HB_STALE_MULTIPLIER", 3)?,
            telemetry_beacon_stale_ttl_sec: parse_num("TELEMETRY_BEACON_STALE_TTL_SEC", 300)?
                .clamp(10, 86_400),
            telemetry_ws_tick_min_ms: parse_num("TELEMETRY_WS_TICK_MIN_MS", 150)?,
            telemetry_ws_tick_max_ms: parse_num("TELEMETRY_WS_TICK_MAX_MS", 500)?,
            telemetry_ws_max_conn_per_user: parse_num("TELEMETRY_WS_MAX_CONN_PER_USER", 5)?,
            default_filter,
            reader_enabled,
            reader_data_topic_filters,
            reader_hb_topic,
            reader_hb_stale_sec: parse_num("RDR_HB_STALE_SEC", 15)?.clamp(3, 3600),
            reader_beacon_stale_ttl_sec: parse_num("RDR_BEACON_STALE_TTL_SEC", 300)?
                .clamp(10, 86_400),
            reader_max_readers: parse_num("RDR_MAX_READERS", 256)?,
            reader_max_unique_devices: parse_num("RDR_MAX_UNIQUE_DEVICES", 5000)?,
            reader_rate_limit_pps: parse_num("RDR_RATE_LIMIT_PPS", 5000)?,
        })
    }

    pub fn reader_topic_policy(&self) -> ReaderTopicPolicy {
        ReaderTopicPolicy {
            enabled: self.reader_enabled,
            data_filters: self.reader_data_topic_filters.clone(),
            hb_topic: self.reader_hb_topic.clone(),
        }
    }

    pub fn effective_database_url(&self) -> String {
        if let Ok(explicit) = env::var("DATABASE_URL") {
            let trimmed = explicit.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
        match self.db_connection {
            DbConnectionKind::Sqlite => {
                let path_str = self.db_sqlite_path.to_string_lossy().replace('\\', "/");
                format!("sqlite://{path_str}?mode=rwc")
            }
            DbConnectionKind::Postgres => {
                let auth = if self.db_password.is_empty() {
                    self.db_username.clone()
                } else {
                    format!("{}:{}", self.db_username, self.db_password)
                };
                format!(
                    "postgres://{}@{}:{}/{}?sslmode={}",
                    auth, self.db_host, self.db_port, self.db_database, self.db_sslmode
                )
            }
        }
    }
}

fn require_non_empty(key: &'static str) -> Result<String, ConfigError> {
    let val = env::var(key).unwrap_or_default();
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return Err(ConfigError::Missing(key));
    }
    Ok(trimmed.to_owned())
}

fn env_or(key: &str, default: &str) -> String {
    env::var(key)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

fn parse_app_scheme(raw: &str) -> Result<AppScheme, ConfigError> {
    match raw.to_ascii_lowercase().as_str() {
        "http" => Ok(AppScheme::Http),
        "https" => Ok(AppScheme::Https),
        _ => Err(ConfigError::Invalid("APP_SCHEME", raw.to_owned())),
    }
}

fn parse_bool(key: &'static str, default: bool) -> Result<bool, ConfigError> {
    match env::var(key) {
        Ok(val) if !val.trim().is_empty() => match val.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => Ok(true),
            "false" | "0" | "no" => Ok(false),
            other => Err(ConfigError::Invalid(key, other.to_owned())),
        },
        _ => Ok(default),
    }
}

fn parse_num<T: std::str::FromStr>(key: &'static str, default: T) -> Result<T, ConfigError> {
    match env::var(key) {
        Ok(val) if !val.trim().is_empty() => val
            .trim()
            .parse::<T>()
            .map_err(|_| ConfigError::Invalid(key, val)),
        _ => Ok(default),
    }
}

fn parse_prefixes(raw: &str) -> Result<Vec<TopicPrefix>, ConfigError> {
    let mut out = Vec::new();
    for seg in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let p = TopicPrefix::parse(seg)
            .map_err(|_| ConfigError::Invalid("MQTT_TOPIC_PREFIXES", seg.to_owned()))?;
        if !out.contains(&p) {
            out.push(p);
        }
    }
    if out.is_empty() {
        return Err(ConfigError::Invalid("MQTT_TOPIC_PREFIXES", raw.to_owned()));
    }
    Ok(out)
}

fn parse_csv_strings(key: &str, default: &str) -> Vec<String> {
    env_or(key, default)
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn parse_csv_u16(key: &'static str) -> Result<Vec<u16>, ConfigError> {
    let raw = env_or(key, "");
    let mut out = Vec::new();
    for seg in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let val = seg
            .parse::<u16>()
            .map_err(|_| ConfigError::Invalid(key, seg.to_owned()))?;
        out.push(val);
    }
    Ok(out)
}

fn optional_path(key: &'static str) -> Result<Option<PathBuf>, ConfigError> {
    match env::var(key) {
        Ok(val) if !val.trim().is_empty() => {
            let p = PathBuf::from(val.trim());
            ensure_file_exists(key, &p)?;
            Ok(Some(p))
        }
        _ => Ok(None),
    }
}

fn ensure_file_exists(key: &'static str, path: &std::path::Path) -> Result<(), ConfigError> {
    if !path.is_file() {
        return Err(ConfigError::MissingTlsFile(key, path.display().to_string()));
    }
    Ok(())
}

fn parse_reader_filters(raw: &str) -> Result<Vec<String>, ConfigError> {
    let mut out = Vec::new();
    for seg in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if seg.starts_with('$') || seg.bytes().any(|b| b.is_ascii_control()) {
            return Err(ConfigError::Invalid(
                "RDR_DATA_TOPIC_FILTERS",
                seg.to_owned(),
            ));
        }
        let owned = seg.to_owned();
        if !out.contains(&owned) {
            out.push(owned);
        }
    }
    if out.is_empty() {
        return Err(ConfigError::Invalid(
            "RDR_DATA_TOPIC_FILTERS",
            raw.to_owned(),
        ));
    }
    Ok(out)
}

fn parse_reader_hb_topic(raw: &str) -> Result<String, ConfigError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('$')
        || trimmed.contains('+')
        || trimmed.contains('#')
        || trimmed.bytes().any(|b| b.is_ascii_control())
    {
        return Err(ConfigError::Invalid("RDR_HB_TOPIC", raw.to_owned()));
    }
    Ok(trimmed.to_owned())
}
