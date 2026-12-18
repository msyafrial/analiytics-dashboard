use laravel::model::model;
use laravel::time::Timestamp;
use serde_json::Value;

#[model]
pub struct FilterPreset {
    pub id: i64,
    pub name: String,
    pub scope_gateway_key: Option<String>,
    pub rules: Value,
    #[default]
    pub is_default: bool,
    pub created_by: Option<i64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
