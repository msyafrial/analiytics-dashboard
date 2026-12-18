use laravel::model::model;
use laravel::time::Timestamp;

#[model]
pub struct Gateway {
    pub id: i64,
    pub mqtt_broker_id: i64,
    pub topic_prefix: String,
    pub device_id: String,
    #[default]
    pub alias: String,
    #[default]
    pub zone: String,
    pub model: Option<String>,
    pub uplink_mode: Option<String>,
    pub ip_wlan: Option<String>,
    pub ip_eth: Option<String>,
    pub firm_ver: Option<String>,
    pub ui_ver: Option<String>,
    pub dev_ver: Option<String>,
    #[default]
    pub status: String,
    pub last_heartbeat_at: Option<Timestamp>,
    #[serde(skip)]
    pub gateway_admin_user_enc: Option<String>,
    #[serde(skip)]
    pub gateway_admin_pass_enc: Option<String>,
    #[default]
    pub last_cmd_seq: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
