use laravel::model::model;
use laravel::time::Timestamp;
use serde_json::Value;

#[model]
pub struct MqttBroker {
    pub id: i64,
    pub name: String,
    #[default]
    pub scheme: String,
    pub host: String,
    #[default]
    pub port: i32,
    pub topic_prefixes: Value,
    pub username: Option<String>,
    #[serde(skip)]
    pub password_enc: Option<String>,
    #[default]
    pub tls_verify: bool,
    #[serde(skip)]
    pub ca_cert_pem_enc: Option<String>,
    #[serde(skip)]
    pub client_cert_pem_enc: Option<String>,
    #[serde(skip)]
    pub client_key_pem_enc: Option<String>,
    #[default]
    pub keepalive_sec: i32,
    #[default]
    pub is_active: bool,
    pub last_connected_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
