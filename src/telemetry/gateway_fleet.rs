use crate::telemetry::realtime_metrics::{SlidingDropWindow, Window60sStats};
use crate::telemetry::types::{DropReason, GatewayId, GatewayKey, TopicPrefix};
use ahash::RandomState;
use compact_str::CompactString;
use dashmap::DashMap;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GatewayStatus {
    Online,
    Stale,
    Offline,
    Restart,
}

impl GatewayStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Stale => "stale",
            Self::Offline => "offline",
            Self::Restart => "restart",
        }
    }

    pub fn from_payload(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "online" => Self::Online,
            "offline" => Self::Offline,
            "restart" => Self::Restart,
            _ => Self::Online,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct GatewayStatusPayload {
    pub status: Option<String>,
    pub device_id: Option<String>,
    pub model: Option<String>,
    pub mode: Option<String>,
    pub ipwlan: Option<String>,
    pub ipeth: Option<String>,
    pub firm_ver: Option<String>,
    pub ui_ver: Option<String>,
    pub dev_ver: Option<String>,
}

#[derive(Clone, Debug)]
pub struct GatewayDiscoveryUpdate {
    pub key: GatewayKey,
    pub status: GatewayStatus,
    pub model: Option<String>,
    pub mode: Option<String>,
    pub ip_wlan: Option<String>,
    pub ip_eth: Option<String>,
    pub firm_ver: Option<String>,
    pub ui_ver: Option<String>,
    pub dev_ver: Option<String>,
    pub last_heartbeat_epoch: i64,
}

#[derive(Debug)]
pub struct TokenBucket {
    tokens_scaled: AtomicU64,
    last_refill_ms: AtomicU64,
    rate_pps: u64,
    burst_capacity_scaled: u64,
}

impl TokenBucket {
    pub fn new(rate_pps: u32, now_ms: u64) -> Self {
        let rate = u64::from(rate_pps.max(100));
        let cap = rate.saturating_mul(2).saturating_mul(1000);
        Self {
            tokens_scaled: AtomicU64::new(cap),
            last_refill_ms: AtomicU64::new(now_ms),
            rate_pps: rate,
            burst_capacity_scaled: cap,
        }
    }

    pub fn try_consume(&self, frames: u64, now_ms: u64) -> bool {
        let last = self.last_refill_ms.load(Ordering::Relaxed);
        if now_ms > last
            && self
                .last_refill_ms
                .compare_exchange(last, now_ms, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            let elapsed_ms = now_ms - last;
            let added = elapsed_ms.saturating_mul(self.rate_pps);
            let _ = self
                .tokens_scaled
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                    Some((cur.saturating_add(added)).min(self.burst_capacity_scaled))
                });
        }

        let cost = frames.saturating_mul(1000);
        self.tokens_scaled
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                cur.checked_sub(cost)
            })
            .is_ok()
    }
}

#[derive(Debug)]
pub struct GatewayRuntimeState {
    pub key: GatewayKey,
    pub db_id: Option<i64>,
    pub alias: parking_lot::RwLock<CompactString>,
    pub zone: parking_lot::RwLock<CompactString>,
    pub meta: parking_lot::RwLock<GatewayMeta>,
    pub status: parking_lot::RwLock<GatewayStatus>,
    pub last_seen_ms: AtomicU64,
    pub last_heartbeat_ms: AtomicU64,
    pub total_packets: AtomicU64,
    pub accepted_packets: AtomicU64,
    pub current_pps: AtomicU64,
    pub peak_pps: AtomicU64,
    pub peak_pps_60s: AtomicU64,
    pub accepted_60s: AtomicU64,
    pub dropped_60s: AtomicU64,
    pub total_60s: AtomicU64,
    pub active_macs: AtomicU64,
    pub drops: SlidingDropWindow,
    pub bucket: TokenBucket,
    dirty_sync: AtomicBool,
}

impl GatewayRuntimeState {
    #[allow(clippy::too_many_arguments)]
    fn new(
        key: GatewayKey,
        db_id: Option<i64>,
        alias: &str,
        zone: &str,
        meta: GatewayMeta,
        status: GatewayStatus,
        default_rate_limit_pps: u32,
        now_ms: u64,
        dirty_sync: bool,
    ) -> Self {
        Self {
            key,
            db_id,
            alias: parking_lot::RwLock::new(CompactString::from(alias)),
            zone: parking_lot::RwLock::new(CompactString::from(zone)),
            meta: parking_lot::RwLock::new(meta),
            status: parking_lot::RwLock::new(status),
            last_seen_ms: AtomicU64::new(now_ms),
            last_heartbeat_ms: AtomicU64::new(now_ms),
            total_packets: AtomicU64::new(0),
            accepted_packets: AtomicU64::new(0),
            current_pps: AtomicU64::new(0),
            peak_pps: AtomicU64::new(0),
            peak_pps_60s: AtomicU64::new(0),
            accepted_60s: AtomicU64::new(0),
            dropped_60s: AtomicU64::new(0),
            total_60s: AtomicU64::new(0),
            active_macs: AtomicU64::new(0),
            drops: SlidingDropWindow::default(),
            bucket: TokenBucket::new(default_rate_limit_pps, now_ms),
            dirty_sync: AtomicBool::new(dirty_sync),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct GatewayMeta {
    pub model: CompactString,
    pub uplink_mode: CompactString,
    pub ip_wlan: CompactString,
    pub ip_eth: CompactString,
    pub firm_ver: CompactString,
    pub ui_ver: CompactString,
    pub dev_ver: CompactString,
}

#[derive(Clone, Debug, Serialize)]
pub struct GatewaySummaryView {
    pub key: String,
    pub prefix: String,
    pub device_id: String,
    pub db_id: Option<i64>,
    pub alias: String,
    pub display_name: String,
    pub zone: String,
    pub status: &'static str,
    pub model: String,
    pub uplink_mode: String,
    pub ip_addr: String,
    pub firm_ver: String,
    pub current_pps: u64,
    pub peak_pps: u64,
    pub peak_pps_60s: u64,
    pub total_packets: u64,
    pub accepted_packets: u64,
    pub dropped_packets: u64,
    pub accepted_60s: u64,
    pub dropped_60s: u64,
    pub accept_pct_label: String,
    pub accept_pct_tone: &'static str,
    pub active_macs: u64,
    pub last_seen_ago: String,
}

pub struct GatewayFleet {
    gateways: DashMap<GatewayKey, GatewayRuntimeState, RandomState>,
    max_gateways: usize,
    default_rate_limit_pps: u32,
    capacity_rejects: AtomicU64,
    sync_tx: mpsc::Sender<GatewayDiscoveryUpdate>,
}

impl GatewayFleet {
    pub fn new(
        max_gateways: usize,
        default_rate_limit_pps: u32,
        sync_tx: mpsc::Sender<GatewayDiscoveryUpdate>,
    ) -> Self {
        Self {
            gateways: DashMap::with_capacity_and_hasher(64, RandomState::new()),
            max_gateways: max_gateways.max(1),
            default_rate_limit_pps,
            capacity_rejects: AtomicU64::new(0),
            sync_tx,
        }
    }

    pub fn ensure_gateway(&self, prefix: &TopicPrefix, device_id: &GatewayId, now_ms: u64) -> bool {
        let key = GatewayKey::new(prefix.clone(), device_id.clone());
        if self.gateways.contains_key(&key) {
            return true;
        }
        if self.gateways.len() >= self.max_gateways {
            self.capacity_rejects.fetch_add(1, Ordering::Relaxed);
            return false;
        }

        let created = GatewayRuntimeState::new(
            key.clone(),
            None,
            "",
            "",
            GatewayMeta::default(),
            GatewayStatus::Online,
            self.default_rate_limit_pps,
            now_ms,
            true,
        );
        let is_new = self.gateways.insert(key.clone(), created).is_none();
        if is_new {
            self.enqueue_sync(GatewayDiscoveryUpdate {
                key,
                status: GatewayStatus::Online,
                model: None,
                mode: None,
                ip_wlan: None,
                ip_eth: None,
                firm_ver: None,
                ui_ver: None,
                dev_ver: None,
                last_heartbeat_epoch: (now_ms / 1000) as i64,
            });
        }
        true
    }

    pub fn record_heartbeat(&self, prefix: &TopicPrefix, device_id: &GatewayId, now_ms: u64) {
        if !self.ensure_gateway(prefix, device_id, now_ms) {
            return;
        }
        let key = GatewayKey::new(prefix.clone(), device_id.clone());
        if let Some(gw) = self.gateways.get(&key) {
            gw.last_seen_ms.store(now_ms, Ordering::Relaxed);
            gw.last_heartbeat_ms.store(now_ms, Ordering::Relaxed);
            *gw.status.write() = GatewayStatus::Online;
            gw.dirty_sync.store(true, Ordering::Relaxed);
        }
    }

    pub fn record_status_json(
        &self,
        prefix: &TopicPrefix,
        device_id: &GatewayId,
        payload: &GatewayStatusPayload,
        now_ms: u64,
    ) {
        if !self.ensure_gateway(prefix, device_id, now_ms) {
            return;
        }
        let key = GatewayKey::new(prefix.clone(), device_id.clone());
        let status = payload
            .status
            .as_deref()
            .map(GatewayStatus::from_payload)
            .unwrap_or(GatewayStatus::Online);

        if let Some(gw) = self.gateways.get(&key) {
            gw.last_seen_ms.store(now_ms, Ordering::Relaxed);
            if status == GatewayStatus::Online {
                gw.last_heartbeat_ms.store(now_ms, Ordering::Relaxed);
            }
            *gw.status.write() = status;
            let mut meta = gw.meta.write();
            if let Some(v) = &payload.model {
                meta.model = CompactString::from(v.trim());
            }
            if let Some(v) = &payload.mode {
                meta.uplink_mode = CompactString::from(v.trim());
            }
            if let Some(v) = &payload.ipwlan {
                meta.ip_wlan = CompactString::from(v.trim());
            }
            if let Some(v) = &payload.ipeth {
                meta.ip_eth = CompactString::from(v.trim());
            }
            if let Some(v) = &payload.firm_ver {
                meta.firm_ver = CompactString::from(v.trim());
            }
            if let Some(v) = &payload.ui_ver {
                meta.ui_ver = CompactString::from(v.trim());
            }
            if let Some(v) = &payload.dev_ver {
                meta.dev_ver = CompactString::from(v.trim());
            }
        }

        self.enqueue_sync(GatewayDiscoveryUpdate {
            key,
            status,
            model: payload.model.clone(),
            mode: payload.mode.clone(),
            ip_wlan: payload.ipwlan.clone(),
            ip_eth: payload.ipeth.clone(),
            firm_ver: payload.firm_ver.clone(),
            ui_ver: payload.ui_ver.clone(),
            dev_ver: payload.dev_ver.clone(),
            last_heartbeat_epoch: (now_ms / 1000) as i64,
        });
    }

    pub fn allow_data_batch(&self, key: &GatewayKey, frame_count: u64, now_ms: u64) -> bool {
        let Some(gw) = self.gateways.get(key) else {
            return false;
        };
        gw.last_seen_ms.store(now_ms, Ordering::Relaxed);
        gw.total_packets.fetch_add(frame_count, Ordering::Relaxed);
        let allowed = gw.bucket.try_consume(frame_count, now_ms);
        if !allowed {
            gw.drops
                .record(DropReason::RateBufferOverflow, frame_count, now_ms);
        }
        allowed
    }

    pub fn record_accepted(&self, key: &GatewayKey) {
        if let Some(gw) = self.gateways.get(key) {
            gw.accepted_packets.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn record_drop(&self, key: &GatewayKey, reason: DropReason, now_ms: u64) {
        if let Some(gw) = self.gateways.get(key) {
            gw.drops.record(reason, 1, now_ms);
        }
    }

    pub fn seed_from_db(
        &self,
        key: GatewayKey,
        db_id: i64,
        alias: &str,
        zone: &str,
        status: GatewayStatus,
        meta: GatewayMeta,
    ) {
        let now_ms = current_epoch_ms();
        if let Some(mut entry) = self.gateways.get_mut(&key) {
            entry.db_id = Some(db_id);
            *entry.alias.write() = CompactString::from(alias);
            *entry.zone.write() = CompactString::from(zone);
            *entry.meta.write() = meta;
            return;
        }
        if self.gateways.len() >= self.max_gateways {
            return;
        }
        self.gateways.insert(
            key.clone(),
            GatewayRuntimeState::new(
                key,
                Some(db_id),
                alias,
                zone,
                meta,
                status,
                self.default_rate_limit_pps,
                now_ms,
                false,
            ),
        );
    }

    pub fn set_db_id(&self, key: &GatewayKey, db_id: i64, alias: Option<&str>, zone: Option<&str>) {
        if let Some(mut gw) = self.gateways.get_mut(key) {
            gw.db_id = Some(db_id);
            if let Some(a) = alias {
                *gw.alias.write() = CompactString::from(a);
            }
            if let Some(z) = zone {
                *gw.zone.write() = CompactString::from(z);
            }
        }
    }

    pub fn watchdog_tick(&self, stale_after_ms: u64, now_ms: u64) {
        for entry in self.gateways.iter() {
            let last_hb = entry.last_heartbeat_ms.load(Ordering::Relaxed);
            if now_ms.saturating_sub(last_hb) > stale_after_ms {
                let mut st = entry.status.write();
                if *st == GatewayStatus::Online {
                    *st = GatewayStatus::Stale;
                }
            }
        }
    }

    pub fn update_rate_snapshot(
        &self,
        key: &GatewayKey,
        pps: u64,
        active_macs: u64,
        win: Window60sStats,
    ) {
        if let Some(gw) = self.gateways.get(key) {
            gw.current_pps.store(pps, Ordering::Relaxed);
            let _ = gw.peak_pps.fetch_max(pps, Ordering::Relaxed);
            gw.peak_pps_60s.store(win.peak_pps_60s, Ordering::Relaxed);
            gw.accepted_60s.store(win.accepted_60s, Ordering::Relaxed);
            gw.dropped_60s.store(win.dropped_60s, Ordering::Relaxed);
            gw.total_60s.store(win.total_60s, Ordering::Relaxed);
            gw.active_macs.store(active_macs, Ordering::Relaxed);
        }
    }

    pub fn reset_counters(&self) {
        self.capacity_rejects.store(0, Ordering::Relaxed);
        for entry in self.gateways.iter() {
            entry.total_packets.store(0, Ordering::Relaxed);
            entry.accepted_packets.store(0, Ordering::Relaxed);
            entry.current_pps.store(0, Ordering::Relaxed);
            entry.peak_pps.store(0, Ordering::Relaxed);
            entry.peak_pps_60s.store(0, Ordering::Relaxed);
            entry.accepted_60s.store(0, Ordering::Relaxed);
            entry.dropped_60s.store(0, Ordering::Relaxed);
            entry.total_60s.store(0, Ordering::Relaxed);
            entry.active_macs.store(0, Ordering::Relaxed);
            entry.drops.reset();
        }
    }

    pub fn list_summaries(&self, now_ms: u64) -> Vec<GatewaySummaryView> {
        let mut list: Vec<GatewaySummaryView> = self
            .gateways
            .iter()
            .map(|entry| {
                let gw = entry.value();
                let alias = gw.alias.read().to_string();
                let zone = gw.zone.read().to_string();
                let meta = gw.meta.read().clone();
                let status = *gw.status.read();
                let last_ms = gw.last_seen_ms.load(Ordering::Relaxed);
                let ago_sec = now_ms.saturating_sub(last_ms) / 1000;
                let ip_addr = select_primary_ip(&meta);
                let display_name = if alias.is_empty() {
                    gw.key.composite().to_string()
                } else {
                    alias.clone()
                };
                let accepted_60s = gw.accepted_60s.load(Ordering::Relaxed);
                let dropped_60s = gw.dropped_60s.load(Ordering::Relaxed);
                let total_60s = gw.total_60s.load(Ordering::Relaxed);
                let win_view =
                    Window60sStats::from_tuples([(total_60s, accepted_60s, dropped_60s)]);
                GatewaySummaryView {
                    key: gw.key.composite().to_string(),
                    prefix: gw.key.prefix.to_string(),
                    device_id: gw.key.device_id.to_string(),
                    db_id: gw.db_id,
                    alias,
                    display_name,
                    zone,
                    status: status.as_str(),
                    model: non_empty_or(meta.model.as_str(), "-"),
                    uplink_mode: non_empty_or(meta.uplink_mode.as_str(), "-"),
                    ip_addr,
                    firm_ver: non_empty_or(meta.firm_ver.as_str(), "-"),
                    current_pps: gw.current_pps.load(Ordering::Relaxed),
                    peak_pps: gw.peak_pps.load(Ordering::Relaxed),
                    peak_pps_60s: gw.peak_pps_60s.load(Ordering::Relaxed),
                    total_packets: gw.total_packets.load(Ordering::Relaxed),
                    accepted_packets: gw.accepted_packets.load(Ordering::Relaxed),
                    dropped_packets: gw.drops.window_60s_total(now_ms),
                    accepted_60s,
                    dropped_60s,
                    accept_pct_label: win_view.acceptance_label(),
                    accept_pct_tone: win_view.acceptance_tone(),
                    active_macs: gw.active_macs.load(Ordering::Relaxed),
                    last_seen_ago: format_ago(ago_sec),
                }
            })
            .collect();
        list.sort_by(|a, b| a.key.cmp(&b.key));
        list
    }

    pub fn get_summary(&self, key: &GatewayKey, now_ms: u64) -> Option<GatewaySummaryView> {
        let target = key.composite();
        self.list_summaries(now_ms)
            .into_iter()
            .find(|g| g.key == target.as_str())
    }

    pub fn count_online(&self) -> usize {
        self.gateways
            .iter()
            .filter(|e| *e.status.read() == GatewayStatus::Online)
            .count()
    }

    pub fn count_total(&self) -> usize {
        self.gateways.len()
    }

    pub fn keys(&self) -> Vec<GatewayKey> {
        self.gateways.iter().map(|e| e.key().clone()).collect()
    }

    pub fn monotonic_drop_total(&self, key: &GatewayKey) -> u64 {
        self.gateways
            .get(key)
            .map(|g| g.drops.monotonic_snapshot().iter().sum())
            .unwrap_or(0)
    }

    pub fn drop_snapshot(&self, scope: &[GatewayKey], now_ms: u64) -> [u64; 8] {
        let mut sum = [0u64; 8];
        if scope.is_empty() {
            for entry in self.gateways.iter() {
                let s = entry.drops.window_60s_snapshot(now_ms);
                for (acc, v) in sum.iter_mut().zip(s.iter()) {
                    *acc = acc.saturating_add(*v);
                }
            }
            return sum;
        }
        for key in scope {
            if let Some(g) = self.gateways.get(key) {
                let s = g.drops.window_60s_snapshot(now_ms);
                for (acc, v) in sum.iter_mut().zip(s.iter()) {
                    *acc = acc.saturating_add(*v);
                }
            }
        }
        sum
    }

    fn enqueue_sync(&self, update: GatewayDiscoveryUpdate) {
        let _ = self.sync_tx.try_send(update);
    }
}

fn select_primary_ip(meta: &GatewayMeta) -> String {
    if !meta.ip_eth.is_empty() && meta.ip_eth != "0.0.0.0" {
        return meta.ip_eth.to_string();
    }
    if !meta.ip_wlan.is_empty() && meta.ip_wlan != "0.0.0.0" {
        return meta.ip_wlan.to_string();
    }
    "-".to_owned()
}

fn non_empty_or(val: &str, fallback: &str) -> String {
    if val.trim().is_empty() {
        fallback.to_owned()
    } else {
        val.to_owned()
    }
}

pub fn format_ago(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m {}s ago", secs / 60, secs % 60)
    } else {
        format!("{}h {}m ago", secs / 3600, (secs % 3600) / 60)
    }
}

pub fn current_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
