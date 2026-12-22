use crate::telemetry::gateway_fleet::{GatewayFleet, current_epoch_ms};
use crate::telemetry::realtime_metrics::Window60sStats;
use crate::telemetry::registry::{BeaconRegistry, LOW_BATTERY_THRESHOLD_PCT};
use crate::telemetry::ring_buffer::CircularRingBuffer;
use crate::telemetry::types::GatewayKey;
use ahash::RandomState;
use dashmap::DashMap;
use parking_lot::Mutex;
use serde::Serialize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::time::{Duration, interval};

const PERF_HISTORY_POINTS: usize = 60;

#[derive(Clone, Debug, Serialize)]
pub struct PerfPoint {
    pub ts_ms: u64,
    pub total_pps: u64,
    pub accepted_pps: u64,
    pub dropped_pps: u64,
    pub unique_macs: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct KpiSnapshot {
    pub active_gateways: usize,
    pub total_gateways: usize,
    pub unique_beacons: usize,
    pub active_5s: usize,
    pub low_battery_count: usize,
    pub battery_reported: usize,
    pub low_battery_tone: &'static str,
    pub throughput_pps: u64,
    pub avg_pps_60s: u64,
    pub dropped_60s: u64,
    pub peak_pps_60s: u64,
    pub avg_rssi: String,
    pub broker_uptime: String,
}

pub struct RateTracker {
    last_total: u64,
    last_accepted: u64,
    last_dropped: u64,
    pub peak_pps: u64,
    pub last_pps: u64,
    last_accepted_pps: u64,
    last_dropped_pps: u64,
    history_60s: CircularRingBuffer<PerfPoint>,
}

impl RateTracker {
    pub fn new() -> Self {
        Self {
            last_total: 0,
            last_accepted: 0,
            last_dropped: 0,
            peak_pps: 0,
            last_pps: 0,
            last_accepted_pps: 0,
            last_dropped_pps: 0,
            history_60s: CircularRingBuffer::new(PERF_HISTORY_POINTS),
        }
    }

    pub fn step(&mut self, total: u64, accepted: u64, dropped: u64, unique: u64, now_ms: u64) {
        let dt_pps = total.saturating_sub(self.last_total);
        let acc_pps = accepted.saturating_sub(self.last_accepted);
        let drp_pps = dropped.saturating_sub(self.last_dropped);
        self.last_total = total;
        self.last_accepted = accepted;
        self.last_dropped = dropped;
        self.last_pps = dt_pps;
        self.last_accepted_pps = acc_pps;
        self.last_dropped_pps = drp_pps;
        self.peak_pps = self.peak_pps.max(dt_pps);
        self.history_60s.push(PerfPoint {
            ts_ms: now_ms,
            total_pps: dt_pps,
            accepted_pps: acc_pps,
            dropped_pps: drp_pps,
            unique_macs: unique,
        });
    }

    pub fn reset(&mut self) {
        self.last_total = 0;
        self.last_accepted = 0;
        self.last_dropped = 0;
        self.peak_pps = 0;
        self.last_pps = 0;
        self.last_accepted_pps = 0;
        self.last_dropped_pps = 0;
        self.history_60s.clear();
    }

    pub fn history(&self) -> Vec<PerfPoint> {
        self.history_60s.iter_oldest_first().cloned().collect()
    }

    pub fn window_60s_stats(&self) -> Window60sStats {
        Window60sStats::from_tuples(
            self.history_60s
                .iter_oldest_first()
                .map(|p| (p.total_pps, p.accepted_pps, p.dropped_pps)),
        )
    }
}

impl Default for RateTracker {
    fn default() -> Self {
        Self::new()
    }
}

pub struct TelemetryAggregator {
    fleet_tracker: Mutex<RateTracker>,
    gateway_trackers: DashMap<GatewayKey, Mutex<RateTracker>, RandomState>,
    broker_connected: AtomicBool,
    broker_connected_since_ms: AtomicU64,
    active_broker_label: parking_lot::RwLock<String>,
}

impl TelemetryAggregator {
    pub fn new() -> Self {
        Self {
            fleet_tracker: Mutex::new(RateTracker::new()),
            gateway_trackers: DashMap::with_capacity_and_hasher(64, RandomState::new()),
            broker_connected: AtomicBool::new(false),
            broker_connected_since_ms: AtomicU64::new(0),
            active_broker_label: parking_lot::RwLock::new(String::from("Disconnected")),
        }
    }

    pub fn set_broker_status(&self, connected: bool, label: &str) {
        let was = self.broker_connected.swap(connected, Ordering::Relaxed);
        *self.active_broker_label.write() = label.to_owned();
        if connected && !was {
            self.broker_connected_since_ms
                .store(current_epoch_ms(), Ordering::Relaxed);
        } else if !connected {
            self.broker_connected_since_ms.store(0, Ordering::Relaxed);
        }
    }

    pub fn is_broker_connected(&self) -> bool {
        self.broker_connected.load(Ordering::Relaxed)
    }

    pub fn broker_label(&self) -> String {
        self.active_broker_label.read().clone()
    }

    pub fn uptime_string(&self, now_ms: u64) -> String {
        if !self.is_broker_connected() {
            return String::from("00:00:00");
        }
        let since = self.broker_connected_since_ms.load(Ordering::Relaxed);
        if since == 0 {
            return String::from("00:00:00");
        }
        let secs = now_ms.saturating_sub(since) / 1000;
        format!(
            "{:02}:{:02}:{:02}",
            secs / 3600,
            (secs % 3600) / 60,
            secs % 60
        )
    }

    pub fn tick_1hz(&self, fleet: &GatewayFleet, registry: &BeaconRegistry, now_ms: u64) {
        let total = registry.total_received();
        let accepted = registry.total_accepted();
        let dropped: u64 = registry.monotonic_drop_snapshot().iter().sum();
        let unique = registry.unique_count(&[]) as u64;

        self.fleet_tracker
            .lock()
            .step(total, accepted, dropped, unique, now_ms);

        for gw_key in fleet.keys() {
            let unique_gw = registry.unique_count(std::slice::from_ref(&gw_key)) as u64;
            let summaries = fleet.get_summary(&gw_key, now_ms);
            if let Some(s) = summaries {
                let gw_dropped = fleet.monotonic_drop_total(&gw_key);
                let tracker = self
                    .gateway_trackers
                    .entry(gw_key.clone())
                    .or_insert_with(|| Mutex::new(RateTracker::new()));
                let mut guard = tracker.lock();
                guard.step(
                    s.total_packets,
                    s.accepted_packets,
                    gw_dropped,
                    unique_gw,
                    now_ms,
                );
                let win = guard.window_60s_stats();
                fleet.update_rate_snapshot(&gw_key, guard.last_pps, unique_gw, win);
            }
        }
    }

    pub fn kpi_snapshot(
        &self,
        fleet: &GatewayFleet,
        registry: &BeaconRegistry,
        scope: &[GatewayKey],
        now_ms: u64,
    ) -> KpiSnapshot {
        let avg_rssi = registry
            .avg_rssi(scope)
            .map(|r| format!("{r} dBm"))
            .unwrap_or_else(|| String::from("--"));
        let active_5s = registry.active_5s_count(scope, now_ms);
        let batt = registry.battery_summary(scope, LOW_BATTERY_THRESHOLD_PCT);

        match scope {
            [] => {
                let guard = self.fleet_tracker.lock();
                let win = guard.window_60s_stats();
                let dropped_60s: u64 = registry.drop_60s_snapshot(now_ms).iter().sum();
                KpiSnapshot {
                    active_gateways: fleet.count_online(),
                    total_gateways: fleet.count_total(),
                    unique_beacons: registry.unique_count(&[]),
                    active_5s,
                    low_battery_count: batt.low_count,
                    battery_reported: batt.reported_count,
                    low_battery_tone: batt.tone(),
                    throughput_pps: guard.last_pps,
                    avg_pps_60s: win.avg_pps_60s,
                    dropped_60s,
                    peak_pps_60s: win.peak_pps_60s,
                    avg_rssi,
                    broker_uptime: self.uptime_string(now_ms),
                }
            }
            [gw_key] => {
                let summary = fleet.get_summary(gw_key, now_ms);
                let win = self
                    .gateway_trackers
                    .get(gw_key)
                    .map(|t| t.lock().window_60s_stats())
                    .unwrap_or_default();
                let dropped_60s: u64 = fleet
                    .drop_snapshot(std::slice::from_ref(gw_key), now_ms)
                    .iter()
                    .sum();
                let cur_pps = summary.as_ref().map_or(0, |s| s.current_pps);
                let is_online = summary.as_ref().is_some_and(|s| s.status == "online");
                KpiSnapshot {
                    active_gateways: usize::from(is_online),
                    total_gateways: 1,
                    unique_beacons: registry.unique_count(scope),
                    active_5s,
                    low_battery_count: batt.low_count,
                    battery_reported: batt.reported_count,
                    low_battery_tone: batt.tone(),
                    throughput_pps: cur_pps,
                    avg_pps_60s: win.avg_pps_60s,
                    dropped_60s,
                    peak_pps_60s: win.peak_pps_60s,
                    avg_rssi,
                    broker_uptime: self.uptime_string(now_ms),
                }
            }
            selected => {
                let summaries = fleet.list_summaries(now_ms);
                let mut active_gateways = 0usize;
                let mut cur_pps = 0u64;
                for gw_key in selected {
                    let key_str = gw_key.composite();
                    if let Some(s) = summaries.iter().find(|g| g.key == key_str.as_str()) {
                        if s.status == "online" {
                            active_gateways += 1;
                        }
                        cur_pps = cur_pps.saturating_add(s.current_pps);
                    }
                }
                let merged = self.perf_series(selected);
                let win = Window60sStats::from_tuples(
                    merged
                        .iter()
                        .map(|p| (p.total_pps, p.accepted_pps, p.dropped_pps)),
                );
                let dropped_60s: u64 = fleet.drop_snapshot(selected, now_ms).iter().sum();
                KpiSnapshot {
                    active_gateways,
                    total_gateways: selected.len(),
                    unique_beacons: registry.unique_count(selected),
                    active_5s,
                    low_battery_count: batt.low_count,
                    battery_reported: batt.reported_count,
                    low_battery_tone: batt.tone(),
                    throughput_pps: cur_pps,
                    avg_pps_60s: win.avg_pps_60s,
                    dropped_60s,
                    peak_pps_60s: win.peak_pps_60s,
                    avg_rssi,
                    broker_uptime: self.uptime_string(now_ms),
                }
            }
        }
    }

    pub fn perf_series(&self, scope: &[GatewayKey]) -> Vec<PerfPoint> {
        match scope {
            [] => self
                .fleet_tracker
                .lock()
                .history_60s
                .iter_oldest_first()
                .cloned()
                .collect(),
            [gw_key] => self
                .gateway_trackers
                .get(gw_key)
                .map(|t| t.lock().history_60s.iter_oldest_first().cloned().collect())
                .unwrap_or_default(),
            selected => {
                let series_list: Vec<Vec<PerfPoint>> = selected
                    .iter()
                    .filter_map(|k| {
                        self.gateway_trackers
                            .get(k)
                            .map(|t| t.lock().history_60s.iter_oldest_first().cloned().collect())
                    })
                    .collect();
                let max_len = series_list
                    .iter()
                    .map(Vec::len)
                    .max()
                    .unwrap_or(0)
                    .min(PERF_HISTORY_POINTS);
                if max_len == 0 {
                    return Vec::new();
                }
                let mut merged = Vec::with_capacity(max_len);
                for i in 0..max_len {
                    let age = max_len - 1 - i;
                    let mut ts_ms = 0u64;
                    let mut total_pps = 0u64;
                    let mut accepted_pps = 0u64;
                    let mut dropped_pps = 0u64;
                    let mut unique_macs = 0u64;
                    for s in &series_list {
                        if let Some(idx) = s.len().checked_sub(1 + age) {
                            let p = &s[idx];
                            ts_ms = ts_ms.max(p.ts_ms);
                            total_pps = total_pps.saturating_add(p.total_pps);
                            accepted_pps = accepted_pps.saturating_add(p.accepted_pps);
                            dropped_pps = dropped_pps.saturating_add(p.dropped_pps);
                            unique_macs = unique_macs.saturating_add(p.unique_macs);
                        }
                    }
                    merged.push(PerfPoint {
                        ts_ms,
                        total_pps,
                        accepted_pps,
                        dropped_pps,
                        unique_macs,
                    });
                }
                merged
            }
        }
    }

    pub fn reset(&self) {
        self.fleet_tracker.lock().reset();
        for tracker in self.gateway_trackers.iter() {
            tracker.lock().reset();
        }
    }
}

impl Default for TelemetryAggregator {
    fn default() -> Self {
        Self::new()
    }
}

pub fn spawn_aggregator_loop(
    fleet: Arc<GatewayFleet>,
    registry: Arc<BeaconRegistry>,
    aggregator: Arc<TelemetryAggregator>,
    hb_stale_multiplier: u64,
    beacon_stale_ttl_sec: u64,
) {
    tokio::spawn(async move {
        let mut ticker = interval(Duration::from_millis(250));
        let stale_after_ms = hb_stale_multiplier.max(1) * 5_000;
        let beacon_stale_ms = beacon_stale_ttl_sec.max(10) * 1_000;
        let mut tick_250: u64 = 0;
        loop {
            ticker.tick().await;
            tick_250 = tick_250.wrapping_add(1);
            let now_ms = current_epoch_ms();
            registry.sample_rssi_tick(tick_250, now_ms);
            if tick_250.is_multiple_of(4) {
                registry.evict_stale_beacons(now_ms, beacon_stale_ms);
                fleet.watchdog_tick(stale_after_ms, now_ms);
                aggregator.tick_1hz(&fleet, &registry, now_ms);
            }
        }
    });
}
