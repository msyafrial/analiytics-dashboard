pub mod aggregator;
pub mod fleet;
pub mod parser;
pub mod registry;
pub mod ssr_renderer;

use crate::config::AppConfig;
use crate::telemetry::reader::aggregator::ReaderAggregator;
use crate::telemetry::reader::fleet::ReaderFleet;
use crate::telemetry::reader::registry::{ReaderBeaconRegistry, ReaderFilterRules};
use crate::telemetry::reader::ssr_renderer::ReaderSsrEngine;
use parking_lot::RwLock;
use std::path::Path;
use std::sync::Arc;

pub struct ReaderTelemetryState {
    pub fleet: Arc<ReaderFleet>,
    pub registry: Arc<ReaderBeaconRegistry>,
    pub aggregator: Arc<ReaderAggregator>,
    pub filter_rules: Arc<RwLock<ReaderFilterRules>>,
    pub ssr: Arc<ReaderSsrEngine>,
    pub hb_stale_sec: u64,
    pub beacon_stale_ttl_sec: u64,
}

impl ReaderTelemetryState {
    pub fn build(cfg: &AppConfig, views_dir: impl AsRef<Path>) -> Arc<Self> {
        let topics_label = if cfg.reader_enabled {
            format!(
                "{} · {}",
                cfg.reader_data_topic_filters.join(", "),
                cfg.reader_hb_topic
            )
        } else {
            String::from("Disabled")
        };
        Arc::new(Self {
            fleet: Arc::new(ReaderFleet::new(
                cfg.reader_max_readers,
                cfg.reader_rate_limit_pps,
            )),
            registry: Arc::new(ReaderBeaconRegistry::new(cfg.reader_max_unique_devices)),
            aggregator: Arc::new(ReaderAggregator::new()),
            filter_rules: Arc::new(RwLock::new(ReaderFilterRules::default())),
            ssr: Arc::new(ReaderSsrEngine::new(views_dir, topics_label)),
            hb_stale_sec: cfg.reader_hb_stale_sec,
            beacon_stale_ttl_sec: cfg.reader_beacon_stale_ttl_sec,
        })
    }
}
