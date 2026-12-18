use crate::telemetry::gateway_fleet::{GatewayFleet, current_epoch_ms};
use crate::telemetry::registry::BeaconRegistry;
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
    pub accepted_frames: u64,
    pub throughput_pps: u64,
    pub dropped_frames: u64,
    pub peak_pps: u64,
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
        let dropped: u64 = registry.global_drop_snapshot().iter().sum();
        let unique = registry.unique_count(None) as u64;

        self.fleet_tracker
            .lock()
            .step(total, accepted, dropped, unique, now_ms);

        for gw_key in fleet.keys() {
            let unique_gw = registry.unique_count(Some(&gw_key)) as u64;
            let summaries = fleet.get_summary(&gw_key, now_ms);
            if let Some(s) = summaries {
                let tracker = self
                    .gateway_trackers
                    .entry(gw_key.clone())
                    .or_insert_with(|| Mutex::new(RateTracker::new()));
                let mut guard = tracker.lock();
                guard.step(
                    s.total_packets,
                    s.accepted_packets,
                    s.dropped_packets,
                    unique_gw,
                    now_ms,
                );
                fleet.update_rate_snapshot(&gw_key, guard.last_pps, unique_gw);
            }
        }
    }

    pub fn kpi_snapshot(
        &self,
        fleet: &GatewayFleet,
        registry: &BeaconRegistry,
        scope: Option<&GatewayKey>,
        now_ms: u64,
    ) -> KpiSnapshot {
        let avg_rssi = registry
            .avg_rssi(scope)
            .map(|r| format!("{r} dBm"))
            .unwrap_or_else(|| String::from("--"));

        match scope {
            None => {
                let guard = self.fleet_tracker.lock();
                let dropped: u64 = registry.global_drop_snapshot().iter().sum();
                KpiSnapshot {
                    active_gateways: fleet.count_online(),
                    total_gateways: fleet.count_total(),
                    unique_beacons: registry.unique_count(None),
                    accepted_frames: registry.total_accepted(),
                    throughput_pps: guard.last_pps,
                    dropped_frames: dropped,
                    peak_pps: guard.peak_pps,
                    avg_rssi,
                    broker_uptime: self.uptime_string(now_ms),
                }
            }
            Some(gw_key) => {
                let summary = fleet.get_summary(gw_key, now_ms);
                let (accepted, dropped, cur_pps, peak_pps) = summary
                    .as_ref()
                    .map(|s| {
                        (
                            s.accepted_packets,
                            s.dropped_packets,
                            s.current_pps,
                            s.peak_pps,
                        )
                    })
                    .unwrap_or((0, 0, 0, 0));
                let is_online = summary.as_ref().is_some_and(|s| s.status == "online");
                KpiSnapshot {
                    active_gateways: usize::from(is_online),
                    total_gateways: 1,
                    unique_beacons: registry.unique_count(Some(gw_key)),
                    accepted_frames: accepted,
                    throughput_pps: cur_pps,
                    dropped_frames: dropped,
                    peak_pps,
                    avg_rssi,
                    broker_uptime: self.uptime_string(now_ms),
                }
            }
        }
    }

    pub fn perf_series(&self, scope: Option<&GatewayKey>) -> Vec<PerfPoint> {
        match scope {
            None => self
                .fleet_tracker
                .lock()
                .history_60s
                .iter_oldest_first()
                .cloned()
                .collect(),
            Some(gw_key) => self
                .gateway_trackers
                .get(gw_key)
                .map(|t| t.lock().history_60s.iter_oldest_first().cloned().collect())
                .unwrap_or_default(),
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
