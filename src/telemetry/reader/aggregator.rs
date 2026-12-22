use crate::telemetry::aggregator::{PerfPoint, RateTracker, TelemetryAggregator};
use crate::telemetry::reader::fleet::ReaderFleet;
use crate::telemetry::reader::registry::{ReaderBeaconRegistry, WEAK_SIGNAL_THRESHOLD_DBM};
use ahash::RandomState;
use compact_str::CompactString;
use dashmap::DashMap;
use parking_lot::Mutex;
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct ReaderKpiSnapshot {
    pub active_readers: usize,
    pub total_readers: usize,
    pub unique_beacons: usize,
    pub active_5s: usize,
    pub weak_signal_count: usize,
    pub weak_signal_tone: &'static str,
    pub throughput_pps: u64,
    pub avg_pps_60s: u64,
    pub dropped_60s: u64,
    pub peak_pps_60s: u64,
    pub avg_rssi: String,
    pub broker_uptime: String,
}

pub struct ReaderAggregator {
    fleet_tracker: Mutex<RateTracker>,
    reader_trackers: DashMap<CompactString, Mutex<RateTracker>, RandomState>,
}

impl ReaderAggregator {
    pub fn new() -> Self {
        Self {
            fleet_tracker: Mutex::new(RateTracker::new()),
            reader_trackers: DashMap::with_capacity_and_hasher(64, RandomState::new()),
        }
    }

    pub fn tick_1hz(&self, fleet: &ReaderFleet, registry: &ReaderBeaconRegistry, now_ms: u64) {
        let total = registry.total_received();
        let accepted = registry.total_accepted();
        let dropped: u64 = registry.monotonic_drop_snapshot().iter().sum();
        let unique = registry.unique_count(None) as u64;

        self.fleet_tracker
            .lock()
            .step(total, accepted, dropped, unique, now_ms);

        for code in fleet.keys() {
            let unique_rdr = registry.unique_count(Some(code.as_str())) as u64;
            if let Some(summary) = fleet.get_summary(code.as_str(), now_ms) {
                let rdr_dropped = fleet.monotonic_drop_total(code.as_str());
                let tracker = self
                    .reader_trackers
                    .entry(code.clone())
                    .or_insert_with(|| Mutex::new(RateTracker::new()));
                let mut guard = tracker.lock();
                guard.step(
                    summary.total_packets,
                    summary.accepted_packets,
                    rdr_dropped,
                    unique_rdr,
                    now_ms,
                );
                let win = guard.window_60s_stats();
                fleet.update_rate_snapshot(code.as_str(), guard.last_pps, unique_rdr, win);
            }
        }
    }

    pub fn kpi_snapshot(
        &self,
        fleet: &ReaderFleet,
        registry: &ReaderBeaconRegistry,
        broker_agg: &TelemetryAggregator,
        scope: Option<&str>,
        now_ms: u64,
    ) -> ReaderKpiSnapshot {
        let avg_rssi = registry
            .avg_rssi(scope)
            .map(|r| format!("{r} dBm"))
            .unwrap_or_else(|| String::from("--"));
        let active_5s = registry.active_5s_count(scope, now_ms);
        let unique_beacons = registry.unique_count(scope);
        let weak_signal_count = registry.weak_signal_count(scope, WEAK_SIGNAL_THRESHOLD_DBM);
        let weak_signal_tone = if unique_beacons == 0 {
            ""
        } else if weak_signal_count == 0 {
            "tone-good"
        } else if weak_signal_count * 2 >= unique_beacons {
            "tone-bad"
        } else {
            "tone-warn"
        };

        match scope {
            None => {
                let guard = self.fleet_tracker.lock();
                let win = guard.window_60s_stats();
                let dropped_60s: u64 = registry.drop_60s_snapshot(now_ms).iter().sum();
                ReaderKpiSnapshot {
                    active_readers: fleet.count_online(),
                    total_readers: fleet.count_total(),
                    unique_beacons,
                    active_5s,
                    weak_signal_count,
                    weak_signal_tone,
                    throughput_pps: guard.last_pps,
                    avg_pps_60s: win.avg_pps_60s,
                    dropped_60s,
                    peak_pps_60s: win.peak_pps_60s,
                    avg_rssi,
                    broker_uptime: broker_agg.uptime_string(now_ms),
                }
            }
            Some(code) => {
                let summary = fleet.get_summary(code, now_ms);
                let win = self
                    .reader_trackers
                    .get(code)
                    .map(|t| t.lock().window_60s_stats())
                    .unwrap_or_default();
                let dropped_60s: u64 = fleet.drop_snapshot(Some(code), now_ms).iter().sum();
                let cur_pps = summary.as_ref().map_or(0, |s| s.current_pps);
                let is_online = summary.as_ref().is_some_and(|s| s.status == "online");
                ReaderKpiSnapshot {
                    active_readers: usize::from(is_online),
                    total_readers: usize::from(summary.is_some()),
                    unique_beacons,
                    active_5s,
                    weak_signal_count,
                    weak_signal_tone,
                    throughput_pps: cur_pps,
                    avg_pps_60s: win.avg_pps_60s,
                    dropped_60s,
                    peak_pps_60s: win.peak_pps_60s,
                    avg_rssi,
                    broker_uptime: broker_agg.uptime_string(now_ms),
                }
            }
        }
    }

    pub fn perf_series(&self, scope: Option<&str>) -> Vec<PerfPoint> {
        match scope {
            None => self.fleet_tracker.lock().history(),
            Some(code) => self
                .reader_trackers
                .get(code)
                .map(|t| t.lock().history())
                .unwrap_or_default(),
        }
    }

    pub fn reset(&self) {
        self.fleet_tracker.lock().reset();
        for tracker in self.reader_trackers.iter() {
            tracker.lock().reset();
        }
    }
}

impl Default for ReaderAggregator {
    fn default() -> Self {
        Self::new()
    }
}

pub fn spawn_reader_aggregator_loop(
    reader: std::sync::Arc<crate::telemetry::reader::ReaderTelemetryState>,
) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(tokio::time::Duration::from_millis(250));
        let stale_after_ms = reader.hb_stale_sec.max(3) * 1_000;
        let beacon_stale_ms = reader.beacon_stale_ttl_sec.max(10) * 1_000;
        let mut tick_250: u64 = 0;
        loop {
            ticker.tick().await;
            tick_250 = tick_250.wrapping_add(1);
            let now_ms = crate::telemetry::gateway_fleet::current_epoch_ms();
            reader.registry.sample_rssi_tick(tick_250, now_ms);
            if tick_250.is_multiple_of(4) {
                reader.registry.evict_stale_beacons(now_ms, beacon_stale_ms);
                reader.fleet.watchdog_tick(stale_after_ms, now_ms);
                reader
                    .aggregator
                    .tick_1hz(&reader.fleet, &reader.registry, now_ms);
            }
        }
    });
}
