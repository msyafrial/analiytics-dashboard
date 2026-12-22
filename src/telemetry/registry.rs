use crate::telemetry::ble_decoder::{DecodedBeacon, extract_battery_pct};
use crate::telemetry::filter_engine::DroppedFrameItem;
use crate::telemetry::frame44::{MqttBleFrame44, Raw44Breakdown};
use crate::telemetry::gateway_fleet::{GatewaySummaryView, format_ago};
use crate::telemetry::proximity::{
    PROX_HISTORY_SLOTS, ProximityConfig, ProximitySeriesPayload, SecRssiHistory,
    evaluate_proximity_series,
};
use crate::telemetry::realtime_metrics::{
    AnalyticsStripView, CoverageStatsView, MixItemView, NodeLoadItemView, RollingRate,
    SignalBandsBuilder, SlidingDropWindow, format_rate_ppm, pct_u8,
};
use crate::telemetry::ring_buffer::CircularRingBuffer;
use crate::telemetry::types::{DropReason, GatewayKey, MacAddress, ProtocolKind, scope_matches};
use ahash::RandomState;
use compact_str::CompactString;
use dashmap::DashMap;
use parking_lot::Mutex;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

const MAX_FIFO_TAIL: usize = 30;
const MAX_DROPPED_TAIL: usize = 10;
const MAX_SLOTS_PER_BEACON: usize = 6;
pub const MAX_GATEWAYS_PER_BEACON: usize = 16;
pub const LOW_BATTERY_THRESHOLD_PCT: u8 = 50;
const CRITICAL_BATTERY_THRESHOLD_PCT: u8 = 20;
const RAW_RSSI_RETENTION_MS: u64 = 60_000;
const MAX_RAW_SAMPLES_PER_PINNED: usize = 10_000;
const MAX_PINNED_BEACONS: usize = 8;

#[derive(Clone, Debug)]
pub struct RawRssiSample {
    pub ts_ms: u64,
    pub node_id: CompactString,
    pub rssi: i8,
}

struct PinnedRawEntry {
    ref_count: usize,
    samples: VecDeque<RawRssiSample>,
}

pub(crate) struct PinnedRawStore<K: Eq + std::hash::Hash + Copy> {
    entries: DashMap<K, PinnedRawEntry, RandomState>,
    active_count: AtomicUsize,
    pin_lock: Mutex<()>,
}

impl<K: Eq + std::hash::Hash + Copy> PinnedRawStore<K> {
    pub(crate) fn new() -> Self {
        Self {
            entries: DashMap::with_capacity_and_hasher(MAX_PINNED_BEACONS, RandomState::new()),
            active_count: AtomicUsize::new(0),
            pin_lock: Mutex::new(()),
        }
    }

    pub(crate) fn pin(&self, key: K) {
        let _guard = self.pin_lock.lock();
        if let Some(mut entry) = self.entries.get_mut(&key) {
            entry.ref_count = entry.ref_count.saturating_add(1);
            return;
        }
        if self.entries.len() >= MAX_PINNED_BEACONS {
            return;
        }
        self.entries.insert(
            key,
            PinnedRawEntry {
                ref_count: 1,
                samples: VecDeque::new(),
            },
        );
        self.active_count
            .store(self.entries.len(), Ordering::Release);
    }

    pub(crate) fn unpin(&self, key: K) {
        let _guard = self.pin_lock.lock();
        let should_remove = if let Some(mut entry) = self.entries.get_mut(&key) {
            entry.ref_count = entry.ref_count.saturating_sub(1);
            entry.ref_count == 0
        } else {
            false
        };
        if should_remove {
            self.entries.remove(&key);
            self.active_count
                .store(self.entries.len(), Ordering::Release);
        }
    }

    pub(crate) fn record(&self, key: K, node_id: CompactString, rssi: i8, now_ms: u64) {
        if self.active_count.load(Ordering::Acquire) == 0 {
            return;
        }
        let Some(mut entry) = self.entries.get_mut(&key) else {
            return;
        };
        let cutoff = now_ms.saturating_sub(RAW_RSSI_RETENTION_MS);
        while entry.samples.front().is_some_and(|s| s.ts_ms < cutoff) {
            entry.samples.pop_front();
        }
        while entry.samples.len() >= MAX_RAW_SAMPLES_PER_PINNED {
            entry.samples.pop_front();
        }
        entry.samples.push_back(RawRssiSample {
            ts_ms: now_ms,
            node_id,
            rssi,
        });
    }

    pub(crate) fn snapshot_window<F>(
        &self,
        key: K,
        now_ms: u64,
        window_sec: u8,
        mut pred: F,
    ) -> Vec<RawRssiSample>
    where
        F: FnMut(&RawRssiSample) -> bool,
    {
        if self.active_count.load(Ordering::Acquire) == 0 {
            return Vec::new();
        }
        let Some(entry) = self.entries.get(&key) else {
            return Vec::new();
        };
        let window_ms = if window_sec <= 10 {
            10_000
        } else {
            RAW_RSSI_RETENTION_MS
        };
        let cutoff = now_ms.saturating_sub(window_ms);
        entry
            .samples
            .iter()
            .filter(|s| s.ts_ms >= cutoff && pred(s))
            .cloned()
            .collect()
    }

    pub(crate) fn clear_samples(&self) {
        for mut entry in self.entries.iter_mut() {
            entry.samples.clear();
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BatteryHealthSummary {
    pub low_count: usize,
    pub critical_count: usize,
    pub reported_count: usize,
}

impl BatteryHealthSummary {
    pub const fn tone(self) -> &'static str {
        if self.reported_count == 0 {
            ""
        } else if self.critical_count > 0 {
            "tone-bad"
        } else if self.low_count > 0 {
            "tone-warn"
        } else {
            "tone-good"
        }
    }
}
const ACTIVE_SCANNER_WINDOW_MS: u64 = 5_000;
const RSSI_FRESH_HOLD_MS: u64 = 3_000;
const RSSI_10S_BUCKETS: usize = 41;
const RSSI_60S_BUCKETS: usize = 61;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct CompactRssi(i8);

impl CompactRssi {
    pub const NONE: Self = Self(i8::MIN);

    pub fn from_option(val: Option<i8>) -> Self {
        match val {
            Some(r) => Self(r.max(i8::MIN + 1)),
            None => Self::NONE,
        }
    }

    pub fn to_option(self) -> Option<i8> {
        (self.0 != i8::MIN).then_some(self.0)
    }
}

pub fn expand_rssi_ring(
    ring: &CircularRingBuffer<CompactRssi>,
    last_ts_ms: u64,
    step_ms: u64,
) -> Vec<RssiBucketPoint> {
    let n = ring.len();
    ring.iter_oldest_first()
        .enumerate()
        .map(|(idx, sample)| {
            let age = (n - 1 - idx) as u64;
            RssiBucketPoint {
                ts_ms: last_ts_ms.saturating_sub(age * step_ms),
                rssi: sample.to_option(),
            }
        })
        .collect()
}

pub(crate) fn has_visible_rssi(
    ring: &CircularRingBuffer<CompactRssi>,
    visible_slots: usize,
) -> bool {
    let skip = ring.len().saturating_sub(visible_slots);
    ring.iter_oldest_first()
        .skip(skip)
        .any(|sample| sample.to_option().is_some())
}

#[derive(Clone, Debug, Serialize)]
pub struct RssiBucketPoint {
    pub ts_ms: u64,
    pub rssi: Option<i8>,
}

#[derive(Clone, Debug)]
pub struct GatewaySighting {
    pub gateway_key: GatewayKey,
    pub last_rssi: i8,
    pub min_rssi: i8,
    pub max_rssi: i8,
    pub rssi_sum: i64,
    pub pkt_count: u64,
    pub last_seen_ms: u64,
    pub rolling_rate: RollingRate,
    ema_rssi: f32,
    acc_250_sum: i32,
    acc_250_cnt: u16,
    acc_1s_sum: i32,
    acc_1s_cnt: u16,
    last_10s_ms: u64,
    last_60s_ms: u64,
    pub rssi_10s: CircularRingBuffer<CompactRssi>,
    pub rssi_60s: CircularRingBuffer<CompactRssi>,
    pub sec_history: SecRssiHistory,
}

impl GatewaySighting {
    fn new(gateway_key: GatewayKey, rssi: i8, now_ms: u64) -> Self {
        let mut rolling_rate = RollingRate::default();
        rolling_rate.record(now_ms);
        let mut s = Self {
            gateway_key,
            last_rssi: rssi,
            min_rssi: rssi,
            max_rssi: rssi,
            rssi_sum: i64::from(rssi),
            pkt_count: 1,
            last_seen_ms: now_ms,
            rolling_rate,
            ema_rssi: f32::from(rssi),
            acc_250_sum: 0,
            acc_250_cnt: 0,
            acc_1s_sum: 0,
            acc_1s_cnt: 0,
            last_10s_ms: now_ms,
            last_60s_ms: now_ms,
            rssi_10s: CircularRingBuffer::new(RSSI_10S_BUCKETS),
            rssi_60s: CircularRingBuffer::new(RSSI_60S_BUCKETS),
            sec_history: SecRssiHistory::new(rssi, now_ms),
        };
        s.rssi_10s.push(CompactRssi::from_option(Some(rssi)));
        s.rssi_60s.push(CompactRssi::from_option(Some(rssi)));
        s
    }

    fn update(&mut self, rssi: i8, now_ms: u64) {
        self.last_rssi = rssi;
        self.min_rssi = self.min_rssi.min(rssi);
        self.max_rssi = self.max_rssi.max(rssi);
        self.rssi_sum = self.rssi_sum.saturating_add(i64::from(rssi));
        self.pkt_count = self.pkt_count.saturating_add(1);
        self.last_seen_ms = now_ms;
        self.rolling_rate.record(now_ms);
        self.ema_rssi = 0.55 * f32::from(rssi) + 0.45 * self.ema_rssi;
        self.acc_250_sum = self.acc_250_sum.saturating_add(i32::from(rssi));
        self.acc_250_cnt = self.acc_250_cnt.saturating_add(1);
        self.acc_1s_sum = self.acc_1s_sum.saturating_add(i32::from(rssi));
        self.acc_1s_cnt = self.acc_1s_cnt.saturating_add(1);
        self.sec_history.record_packet(rssi);
    }

    fn sample_250ms(&mut self, now_ms: u64) {
        let rssi = sample_window_slot(
            &mut self.acc_250_sum,
            &mut self.acc_250_cnt,
            &mut self.ema_rssi,
            self.last_seen_ms,
            now_ms,
        );
        self.last_10s_ms = now_ms;
        self.rssi_10s.push(CompactRssi::from_option(rssi));
    }

    fn sample_1s(&mut self, now_ms: u64) {
        let rssi = sample_window_slot(
            &mut self.acc_1s_sum,
            &mut self.acc_1s_cnt,
            &mut self.ema_rssi,
            self.last_seen_ms,
            now_ms,
        );
        self.last_60s_ms = now_ms;
        self.rssi_60s.push(CompactRssi::from_option(rssi));
        self.sec_history.commit_second(now_ms);
    }
}

pub fn sample_window_slot(
    acc_sum: &mut i32,
    acc_cnt: &mut u16,
    ema_rssi: &mut f32,
    last_seen_ms: u64,
    now_ms: u64,
) -> Option<i8> {
    if *acc_cnt > 0 {
        let mean = (*acc_sum as f32) / f32::from(*acc_cnt);
        *ema_rssi = 0.60 * mean + 0.40 * *ema_rssi;
        *acc_sum = 0;
        *acc_cnt = 0;
        Some(ema_rssi.round().clamp(-100.0, -10.0) as i8)
    } else if now_ms.saturating_sub(last_seen_ms) <= RSSI_FRESH_HOLD_MS {
        Some(ema_rssi.round().clamp(-100.0, -10.0) as i8)
    } else {
        None
    }
}

#[derive(Clone, Debug)]
pub struct BeaconSlotRecord {
    pub protocol: ProtocolKind,
    pub gateway_key: GatewayKey,
    pub rssi: i8,
    pub last_seen_ms: u64,
    pub pkt_count: u64,
    pub frame: MqttBleFrame44,
    pub decoded: DecodedBeacon,
}

#[derive(Clone, Debug)]
pub struct UniqueBeaconEntry {
    pub discovery_seq: u64,
    pub mac: MacAddress,
    pub primary_protocol: ProtocolKind,
    pub first_seen_ms: u64,
    pub last_seen_ms: u64,
    pub total_packets: u64,
    pub strongest_gateway: GatewayKey,
    pub best_active_rssi: i8,
    pub battery_pct: Option<u8>,
    pub by_gateway: HashMap<GatewayKey, GatewaySighting>,
    pub slots: Vec<BeaconSlotRecord>,
}

#[derive(Clone, Debug, Serialize)]
pub struct FifoStreamItem {
    pub seq: u64,
    pub time_label: String,
    pub timestamp_ms: u64,
    pub gateway_key: String,
    pub mac: String,
    pub protocol: &'static str,
    pub protocol_label: &'static str,
    pub vendor_class: &'static str,
    pub rssi: i8,
    pub rssi_bars: u8,
    pub rssi_tone: &'static str,
    pub summary: String,
    pub pdu_label: String,
    pub payload_len: u8,
    pub raw_key: String,
    pub search_blob: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ScannerSightingView {
    pub gateway_key: String,
    pub rssi: i8,
    pub rssi_bars: u8,
    pub rssi_tone: &'static str,
    pub avg_rssi: i32,
    pub rate_ppm: u32,
    pub rate_label: String,
    pub last_seen_ago: String,
    pub is_strongest: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct BeaconSlotView {
    pub slot_index: usize,
    pub raw_key: String,
    pub protocol_code: &'static str,
    pub protocol_label: &'static str,
    pub vendor_class: &'static str,
    pub gateway_key: String,
    pub rssi: i8,
    pub rssi_tone: &'static str,
    pub last_seen_ago: String,
    pub alarm_triggered: bool,
    pub fields: Vec<crate::telemetry::ble_decoder::DecodedField>,
    pub raw_open: bool,
    pub raw_breakdown: Option<Raw44Breakdown>,
    pub frame_open: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct UniqueBeaconView {
    pub mac: String,
    pub strongest_gateway: String,
    pub extra_scanners: usize,
    pub rssi: i8,
    pub rssi_bars: u8,
    pub rssi_tone: &'static str,
    pub frame_count: usize,
    pub rate_ppm: u32,
    pub rate_label: String,
    pub last_seen_ago: String,
    pub card_open: bool,
    pub primary_vendor_class: &'static str,
    pub sightings: Vec<ScannerSightingView>,
    pub slots: Vec<BeaconSlotView>,
}

#[derive(Clone, Debug, Serialize)]
pub struct UniqueIbeaconCardView {
    pub ibeacon_key: String,
    pub uuid: String,
    pub major: u16,
    pub minor: u16,
    pub mac: String,
    pub protocol_label: &'static str,
    pub vendor_class: &'static str,
    pub battery: String,
    pub ranging: String,
    pub strongest_gateway: String,
    pub extra_scanners: usize,
    pub rate_ppm: u32,
    pub rate_label: String,
    pub last_seen_ago: String,
    pub card_open: bool,
    pub sightings: Vec<ScannerSightingView>,
    pub raw_key: String,
    pub raw_open: bool,
    pub raw_breakdown: Option<Raw44Breakdown>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ScannerRssiCurve {
    pub gateway_key: String,
    pub color_index: usize,
    pub points: Vec<RssiBucketPoint>,
    pub last_rssi: i8,
    pub min_rssi: i8,
    pub max_rssi: i8,
    pub avg_rssi: i32,
}

#[derive(Clone, Debug, Serialize)]
pub struct RssiChartSeriesPayload {
    pub mac: String,
    pub window_sec: u8,
    pub step_ms: u32,
    pub visible_slots: usize,
    pub last_rssi: Option<i8>,
    pub min_rssi: Option<i8>,
    pub max_rssi: Option<i8>,
    pub avg_rssi: Option<i32>,
    pub curves: Vec<ScannerRssiCurve>,
}

pub struct UniquePageQuery<'a> {
    pub scope: &'a [GatewayKey],
    pub search: &'a str,
    pub page: u32,
    pub per_page: usize,
    pub expanded_macs: &'a std::collections::HashSet<MacAddress>,
    pub expanded_frames: &'a std::collections::HashSet<CompactString>,
    pub raw_open_keys: &'a std::collections::HashSet<CompactString>,
    pub now_ms: u64,
}

pub struct UniqueIbeaconPageQuery<'a> {
    pub scope: &'a [GatewayKey],
    pub search: &'a str,
    pub page: u32,
    pub per_page: usize,
    pub expanded_keys: &'a std::collections::HashSet<CompactString>,
    pub raw_open_keys: &'a std::collections::HashSet<CompactString>,
    pub now_ms: u64,
}

pub struct BeaconRegistry {
    entries: DashMap<MacAddress, UniqueBeaconEntry, RandomState>,
    fifo_tail: Mutex<CircularRingBuffer<FifoStreamItem>>,
    dropped_tail: Mutex<CircularRingBuffer<DroppedFrameItem>>,
    latest_frames: DashMap<CompactString, MqttBleFrame44, RandomState>,
    pinned_raw: PinnedRawStore<MacAddress>,
    global_drops: SlidingDropWindow,
    total_received: AtomicU64,
    total_accepted: AtomicU64,
    seq_counter: AtomicU64,
    next_discovery_seq: AtomicU64,
    max_unique_devices: usize,
}

impl BeaconRegistry {
    pub fn new(max_unique_devices: usize) -> Self {
        Self {
            entries: DashMap::with_capacity_and_hasher_and_shard_amount(
                max_unique_devices.min(8192),
                RandomState::new(),
                64,
            ),
            fifo_tail: Mutex::new(CircularRingBuffer::new(MAX_FIFO_TAIL)),
            dropped_tail: Mutex::new(CircularRingBuffer::new(MAX_DROPPED_TAIL)),
            latest_frames: DashMap::with_capacity_and_hasher(1024, RandomState::new()),
            pinned_raw: PinnedRawStore::new(),
            global_drops: SlidingDropWindow::default(),
            total_received: AtomicU64::new(0),
            total_accepted: AtomicU64::new(0),
            seq_counter: AtomicU64::new(0),
            next_discovery_seq: AtomicU64::new(1),
            max_unique_devices: max_unique_devices.max(32),
        }
    }

    pub fn pin_raw_rssi(&self, mac: MacAddress) {
        self.pinned_raw.pin(mac);
    }

    pub fn unpin_raw_rssi(&self, mac: MacAddress) {
        self.pinned_raw.unpin(mac);
    }

    pub fn snapshot_raw_rssi(
        &self,
        mac: MacAddress,
        window_sec: u8,
        scope: &[GatewayKey],
        now_ms: u64,
    ) -> Vec<RawRssiSample> {
        self.pinned_raw
            .snapshot_window(mac, now_ms, window_sec, |s| {
                scope.is_empty() || scope.iter().any(|k| k.composite() == s.node_id)
            })
    }

    pub fn record_received(&self, count: u64) {
        self.total_received.fetch_add(count, Ordering::Relaxed);
    }

    pub fn record_accepted(
        &self,
        gateway_key: &GatewayKey,
        frame: &MqttBleFrame44,
        decoded: DecodedBeacon,
        now_ms: u64,
    ) {
        let seq = self.seq_counter.fetch_add(1, Ordering::Relaxed) + 1;
        self.total_accepted.fetch_add(1, Ordering::Relaxed);

        let slot_idx = self.upsert_beacon(gateway_key, frame, &decoded, now_ms);
        let mac_str = frame.mac.to_compact();
        let raw_key = compact_str::format_compact!("{mac_str}#{slot_idx}");
        let fifo_raw_key = compact_str::format_compact!("fifo#{mac_str}");
        self.latest_frames.insert(raw_key.clone(), *frame);
        self.latest_frames.insert(fifo_raw_key.clone(), *frame);

        self.pinned_raw
            .record(frame.mac, gateway_key.composite(), frame.rssi.0, now_ms);

        let item = build_fifo_item(seq, gateway_key, frame, &decoded, &raw_key, now_ms);
        self.fifo_tail.lock().push(item);
    }

    pub fn record_dropped(
        &self,
        gateway_key: &GatewayKey,
        mac: MacAddress,
        rssi: i8,
        reason: DropReason,
        detail: CompactString,
        now_ms: u64,
    ) {
        self.global_drops.record(reason, 1, now_ms);
        let seq = self.seq_counter.fetch_add(1, Ordering::Relaxed) + 1;
        let item = DroppedFrameItem::new(
            seq,
            format_local_ms(now_ms),
            (now_ms / 1000) as u32,
            gateway_key.composite(),
            mac,
            rssi,
            reason,
            detail,
        );
        self.dropped_tail.lock().push(item);
    }

    pub fn record_drop_counter_only(&self, reason: DropReason, count: u64, now_ms: u64) {
        self.global_drops.record(reason, count, now_ms);
    }

    pub fn delete_beacon(&self, mac: MacAddress) -> bool {
        self.entries.remove(&mac).is_some()
    }

    pub fn reset_view_state(&self) {
        self.entries.clear();
        self.fifo_tail.lock().clear();
        self.dropped_tail.lock().clear();
        self.latest_frames.clear();
        self.pinned_raw.clear_samples();
        self.global_drops.reset();
        self.total_received.store(0, Ordering::Relaxed);
        self.total_accepted.store(0, Ordering::Relaxed);
    }

    pub fn get_raw_breakdown(&self, key: &str) -> Option<Raw44Breakdown> {
        self.latest_frames.get(key).map(|f| f.breakdown())
    }

    pub fn total_received(&self) -> u64 {
        self.total_received.load(Ordering::Relaxed)
    }

    pub fn total_accepted(&self) -> u64 {
        self.total_accepted.load(Ordering::Relaxed)
    }

    pub fn monotonic_drop_snapshot(&self) -> [u64; 8] {
        self.global_drops.monotonic_snapshot()
    }

    pub fn drop_60s_snapshot(&self, now_ms: u64) -> [u64; 8] {
        self.global_drops.window_60s_snapshot(now_ms)
    }

    pub fn active_5s_count(&self, scope: &[GatewayKey], now_ms: u64) -> usize {
        self.entries
            .iter()
            .filter(|entry| {
                let last_ms = if scope.is_empty() {
                    entry.last_seen_ms
                } else {
                    match scope
                        .iter()
                        .filter_map(|gw| entry.by_gateway.get(gw).map(|s| s.last_seen_ms))
                        .max()
                    {
                        Some(ms) => ms,
                        None => return false,
                    }
                };
                now_ms.saturating_sub(last_ms) <= ACTIVE_SCANNER_WINDOW_MS
            })
            .count()
    }

    pub fn analytics_snapshot(
        &self,
        scope: &[GatewayKey],
        gateways: &[GatewaySummaryView],
        now_ms: u64,
    ) -> AnalyticsStripView {
        let mut bands = SignalBandsBuilder::default();
        let mut proto_counts = [0usize; 5];
        let mut single_cnt = 0usize;
        let mut multi_cnt = 0usize;
        let mut active_5s = 0usize;

        for entry in self.entries.iter() {
            let v = entry.value();
            let (rssi, seen_ms) = if scope.is_empty() {
                (v.best_active_rssi, v.last_seen_ms)
            } else {
                let mut best_rssi: Option<i8> = None;
                let mut latest_ms = 0u64;
                let mut matched = false;
                for gw in scope {
                    if let Some(s) = v.by_gateway.get(gw) {
                        matched = true;
                        best_rssi = Some(best_rssi.map_or(s.last_rssi, |b| b.max(s.last_rssi)));
                        latest_ms = latest_ms.max(s.last_seen_ms);
                    }
                }
                if !matched {
                    continue;
                }
                (best_rssi.unwrap_or(v.best_active_rssi), latest_ms)
            };
            bands.push(rssi);
            if now_ms.saturating_sub(seen_ms) <= ACTIVE_SCANNER_WINDOW_MS {
                active_5s += 1;
            }
            let p_idx = v.primary_protocol.mix_bucket();
            proto_counts[p_idx] += 1;
            if v.by_gateway.len() >= 2 {
                multi_cnt += 1;
            } else {
                single_cnt += 1;
            }
        }

        let bands_view = bands.finish();
        let proto_defs = [
            ("iBeacon", "bar-apple", proto_counts[0]),
            ("Eddystone", "bar-eddy", proto_counts[1]),
            ("MOKO", "bar-moko", proto_counts[2]),
            ("Minew", "bar-minew", proto_counts[3]),
            ("Raw BLE", "bar-raw", proto_counts[4]),
        ];
        let mix_items: Vec<MixItemView> = proto_defs
            .into_iter()
            .filter(|(_, _, c)| *c > 0)
            .map(|(label, bar_class, count)| MixItemView {
                label: label.to_owned(),
                bar_class,
                count,
                pct: pct_u8(count, bands_view.total),
            })
            .collect();

        let scoped_keys: Vec<compact_str::CompactString> =
            scope.iter().map(GatewayKey::composite).collect();
        let total_pps: u64 = gateways
            .iter()
            .filter(|g| scoped_keys.is_empty() || scoped_keys.iter().any(|k| g.key == k.as_str()))
            .map(|g| g.current_pps)
            .sum();
        let mut sorted_gws: Vec<&GatewaySummaryView> = gateways
            .iter()
            .filter(|g| scoped_keys.is_empty() || scoped_keys.iter().any(|k| g.key == k.as_str()))
            .collect();
        sorted_gws.sort_by_key(|g| std::cmp::Reverse(g.current_pps));
        let top_nodes: Vec<NodeLoadItemView> = sorted_gws
            .into_iter()
            .take(3)
            .map(|g| NodeLoadItemView {
                name: g.display_name.clone(),
                pps: g.current_pps,
                pct: pct_u8(g.current_pps as usize, total_pps as usize),
                beacons: g.active_macs,
                status: g.status,
            })
            .collect();

        AnalyticsStripView {
            bands: bands_view,
            mix_title: "Protocol Mix",
            mix_empty: "No active protocols in current scope",
            mix_items,
            fleet_title: "Scanner Coverage & Load (60s)",
            fleet_empty: "No active gateways reporting",
            coverage: CoverageStatsView::from_counts(single_cnt, multi_cnt, active_5s),
            top_nodes,
        }
    }

    pub fn unique_count(&self, scope: &[GatewayKey]) -> usize {
        if scope.is_empty() {
            return self.entries.len();
        }
        self.entries
            .iter()
            .filter(|e| scope.iter().any(|gw| e.by_gateway.contains_key(gw)))
            .count()
    }

    pub fn avg_rssi(&self, scope: &[GatewayKey]) -> Option<i32> {
        let mut sum: i64 = 0;
        let mut count: i64 = 0;
        for entry in self.entries.iter() {
            let rssi = if scope.is_empty() {
                Some(entry.best_active_rssi)
            } else {
                scope
                    .iter()
                    .filter_map(|gw| entry.by_gateway.get(gw).map(|s| s.last_rssi))
                    .max()
            };
            if let Some(r) = rssi {
                sum += i64::from(r);
                count += 1;
            }
        }
        (count > 0).then(|| (sum / count) as i32)
    }

    pub fn battery_summary(&self, scope: &[GatewayKey], threshold_pct: u8) -> BatteryHealthSummary {
        let mut summary = BatteryHealthSummary::default();
        for entry in self.entries.iter() {
            if !scope.is_empty() && !scope.iter().any(|gw| entry.by_gateway.contains_key(gw)) {
                continue;
            }
            if let Some(pct) = entry.battery_pct {
                summary.reported_count += 1;
                if pct <= threshold_pct {
                    summary.low_count += 1;
                }
                if pct <= CRITICAL_BATTERY_THRESHOLD_PCT {
                    summary.critical_count += 1;
                }
            }
        }
        summary
    }

    pub fn fifo_snapshot(
        &self,
        scope: &[GatewayKey],
        search: &str,
        limit: usize,
    ) -> Vec<FifoStreamItem> {
        let scope_strs: Vec<compact_str::CompactString> =
            scope.iter().map(GatewayKey::composite).collect();
        let q = search.trim().to_ascii_lowercase();
        let guard = self.fifo_tail.lock();
        guard
            .iter_newest_first()
            .into_iter()
            .filter(|item| {
                let scope_ok = scope_strs.is_empty()
                    || scope_strs.iter().any(|s| item.gateway_key == s.as_str());
                let search_ok = q.is_empty() || item.search_blob.contains(&q);
                scope_ok && search_ok
            })
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn dropped_snapshot(
        &self,
        scope: &[GatewayKey],
        reason_filter: Option<u8>,
        search: &str,
        limit: usize,
    ) -> Vec<DroppedFrameItem> {
        let scope_strs: Vec<compact_str::CompactString> =
            scope.iter().map(GatewayKey::composite).collect();
        let q = search.trim().to_ascii_lowercase();
        let guard = self.dropped_tail.lock();
        guard
            .iter_newest_first()
            .into_iter()
            .filter(|item| {
                let scope_ok = scope_strs.is_empty()
                    || scope_strs.iter().any(|s| item.gateway_key == s.as_str());
                let reason_ok = reason_filter.is_none_or(|c| item.reason.code() == c);
                let search_ok = q.is_empty()
                    || item.mac.to_ascii_lowercase().contains(&q)
                    || item.reason_label.to_ascii_lowercase().contains(&q)
                    || item.gateway_key.to_ascii_lowercase().contains(&q);
                scope_ok && reason_ok && search_ok
            })
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn query_unique_page(
        &self,
        q: UniquePageQuery<'_>,
    ) -> (Vec<UniqueBeaconView>, usize, u32, u32) {
        let search_q = q.search.trim().to_ascii_lowercase();
        let mut keys: Vec<(u64, MacAddress)> = self
            .entries
            .iter()
            .filter_map(|e| {
                let v = e.value();
                if !q.scope.is_empty() && !q.scope.iter().any(|gw| v.by_gateway.contains_key(gw)) {
                    return None;
                }
                if !search_q.is_empty() && !entry_matches_query(v, &search_q) {
                    return None;
                }
                Some((v.discovery_seq, v.mac))
            })
            .collect();

        keys.sort_unstable_by_key(|(seq, _)| *seq);

        let total_items = keys.len();
        let total_pages = total_items.div_ceil(q.per_page).max(1) as u32;
        let current_page = q.page.clamp(1, total_pages);
        let start = usize::from(current_page as u16 - 1).saturating_mul(q.per_page);

        let views = keys
            .into_iter()
            .skip(start)
            .take(q.per_page)
            .filter_map(|(_, mac)| {
                let entry_ref = self.entries.get(&mac)?;
                Some(build_unique_view(
                    entry_ref.value(),
                    q.scope,
                    q.expanded_macs,
                    q.expanded_frames,
                    q.raw_open_keys,
                    q.now_ms,
                ))
            })
            .collect();

        (views, total_items, current_page, total_pages)
    }

    pub fn query_unique_ibeacon_page(
        &self,
        q: UniqueIbeaconPageQuery<'_>,
    ) -> (Vec<UniqueIbeaconCardView>, usize, u32, u32) {
        let search_q = q.search.trim().to_ascii_lowercase();
        let mut keys: Vec<(u64, MacAddress)> = self
            .entries
            .iter()
            .filter_map(|entry_ref| {
                let entry = entry_ref.value();
                if !q.scope.is_empty()
                    && !q.scope.iter().any(|gw| entry.by_gateway.contains_key(gw))
                {
                    return None;
                }
                let (_, slot) = pick_best_ibeacon_slot(entry)?;
                let (Some(uuid), Some(major), Some(minor)) = (
                    slot.decoded.uuid.as_deref(),
                    slot.decoded.major,
                    slot.decoded.minor,
                ) else {
                    return None;
                };
                if !search_q.is_empty()
                    && !ibeacon_entry_matches(entry, slot.protocol, uuid, major, minor, &search_q)
                {
                    return None;
                }
                Some((entry.discovery_seq, entry.mac))
            })
            .collect();

        keys.sort_unstable_by_key(|(seq, _)| *seq);

        let total_items = keys.len();
        let total_pages = total_items.div_ceil(q.per_page).max(1) as u32;
        let current_page = q.page.clamp(1, total_pages);
        let start = usize::from(current_page as u16 - 1).saturating_mul(q.per_page);

        let views = keys
            .into_iter()
            .skip(start)
            .take(q.per_page)
            .filter_map(|(_, mac)| {
                let entry_ref = self.entries.get(&mac)?;
                let entry = entry_ref.value();
                let (slot_idx, slot) = pick_best_ibeacon_slot(entry)?;
                let (Some(uuid), Some(major), Some(minor)) = (
                    slot.decoded.uuid.as_deref(),
                    slot.decoded.major,
                    slot.decoded.minor,
                ) else {
                    return None;
                };
                let mac_str = entry.mac.to_compact();
                let raw_key = compact_str::format_compact!("{mac_str}#{slot_idx}");
                let battery = pick_ibeacon_field(entry, "battery");
                let ranging = pick_ibeacon_field(entry, "ranging");
                let acc = UniqueIbeaconAcc {
                    ibeacon_key: mac_str,
                    uuid: uuid.to_owned(),
                    major,
                    minor,
                    mac: entry.mac,
                    protocol: slot.protocol,
                    battery,
                    ranging,
                    strongest_gateway: entry.strongest_gateway.clone(),
                    last_seen_ms: entry.last_seen_ms,
                    raw_key,
                    best_frame: slot.frame,
                    by_gateway: entry
                        .by_gateway
                        .iter()
                        .map(|(gw, s)| {
                            (
                                gw.clone(),
                                MergedIbeaconSighting {
                                    last_rssi: s.last_rssi,
                                    rssi_sum: s.rssi_sum,
                                    pkt_count: s.pkt_count,
                                    rate_ppm: s.rolling_rate.rate_ppm(q.now_ms),
                                    last_seen_ms: s.last_seen_ms,
                                },
                            )
                        })
                        .collect(),
                };
                Some(build_unique_ibeacon_view(
                    &acc,
                    q.scope,
                    q.expanded_keys,
                    q.raw_open_keys,
                    q.now_ms,
                ))
            })
            .collect();

        (views, total_items, current_page, total_pages)
    }

    pub fn list_mac_options(
        &self,
        scope: &[GatewayKey],
        search: &str,
    ) -> Vec<(String, String, i8)> {
        let q = search.trim().to_ascii_lowercase();
        let mut opts: Vec<(u64, String, String, i8)> = self
            .entries
            .iter()
            .filter_map(|e| {
                let v = e.value();
                if !scope.is_empty() && !scope.iter().any(|gw| v.by_gateway.contains_key(gw)) {
                    return None;
                }
                let mac_str = v.mac.to_string();
                let proto = v.primary_protocol.label().to_owned();
                if !q.is_empty()
                    && !mac_str.to_ascii_lowercase().contains(&q)
                    && !proto.to_ascii_lowercase().contains(&q)
                {
                    return None;
                }
                let rssi = if scope.is_empty() {
                    v.best_active_rssi
                } else {
                    scope
                        .iter()
                        .filter_map(|gw| v.by_gateway.get(gw).map(|s| s.last_rssi))
                        .max()
                        .unwrap_or(v.best_active_rssi)
                };
                Some((v.discovery_seq, mac_str, proto, rssi))
            })
            .collect();
        opts.sort_by_key(|a| a.0);
        opts.into_iter()
            .take(80)
            .map(|(_, m, p, r)| (m, p, r))
            .collect()
    }

    pub fn contains_mac_in_scope(&self, mac: MacAddress, scope: &[GatewayKey]) -> bool {
        let Some(entry) = self.entries.get(&mac) else {
            return false;
        };
        scope.is_empty() || scope.iter().any(|gw| entry.by_gateway.contains_key(gw))
    }

    pub fn first_mac_in_scope(&self, scope: &[GatewayKey]) -> Option<MacAddress> {
        self.entries
            .iter()
            .filter_map(|e| {
                let v = e.value();
                if !scope.is_empty() && !scope.iter().any(|gw| v.by_gateway.contains_key(gw)) {
                    return None;
                }
                Some((v.discovery_seq, v.mac))
            })
            .min_by_key(|(seq, _)| *seq)
            .map(|(_, mac)| mac)
    }

    pub fn sample_rssi_tick(&self, tick_250: u64, now_ms: u64) {
        let sample_1s = tick_250.is_multiple_of(4);
        for mut entry in self.entries.iter_mut() {
            for sighting in entry.by_gateway.values_mut() {
                sighting.sample_250ms(now_ms);
                if sample_1s {
                    sighting.sample_1s(now_ms);
                }
            }
        }
    }

    pub fn evict_stale_beacons(&self, now_ms: u64, stale_ttl_ms: u64) -> usize {
        let mut evicted_keys: Vec<(MacAddress, usize)> = Vec::new();
        self.entries.retain(|mac, entry| {
            entry
                .by_gateway
                .retain(|_, s| now_ms.saturating_sub(s.last_seen_ms) <= stale_ttl_ms);
            if entry.by_gateway.is_empty()
                || now_ms.saturating_sub(entry.last_seen_ms) > stale_ttl_ms
            {
                evicted_keys.push((*mac, entry.slots.len()));
                return false;
            }
            recompute_strongest_gateway(entry, now_ms);
            true
        });

        for (mac, slot_count) in &evicted_keys {
            let mac_str = mac.to_compact();
            self.latest_frames
                .remove(&compact_str::format_compact!("fifo#{mac_str}"));
            for slot_idx in 0..*slot_count {
                self.latest_frames
                    .remove(&compact_str::format_compact!("{mac_str}#{slot_idx}"));
            }
        }

        evicted_keys.len()
    }

    pub fn build_rssi_series(
        &self,
        mac: MacAddress,
        window_sec: u8,
        scope: &[GatewayKey],
    ) -> RssiChartSeriesPayload {
        let is_fast = window_sec <= 10;
        let step_ms = if is_fast { 250 } else { 1000 };
        let visible_slots = if is_fast { 40 } else { 60 };

        let Some(entry) = self.entries.get(&mac) else {
            return RssiChartSeriesPayload {
                mac: mac.to_string(),
                window_sec,
                step_ms,
                visible_slots,
                last_rssi: None,
                min_rssi: None,
                max_rssi: None,
                avg_rssi: None,
                curves: Vec::new(),
            };
        };

        let mut sightings: Vec<&GatewaySighting> = entry
            .by_gateway
            .values()
            .filter(|s| {
                let ring = if is_fast { &s.rssi_10s } else { &s.rssi_60s };
                scope_matches(scope, &s.gateway_key) && has_visible_rssi(ring, visible_slots)
            })
            .collect();
        sightings.sort_by_key(|a| {
            (
                std::cmp::Reverse(a.last_rssi),
                std::cmp::Reverse(a.pkt_count),
                a.gateway_key.composite().to_owned(),
            )
        });
        let limit = if scope.is_empty() { 5 } else { 8 };
        let mut selected: Vec<&GatewaySighting> = sightings.into_iter().take(limit).collect();
        selected.sort_by(|a, b| a.gateway_key.cmp(&b.gateway_key));

        let mut curves = Vec::with_capacity(selected.len());
        let mut all_min: Option<i8> = None;
        let mut all_max: Option<i8> = None;
        let mut all_sum: i64 = 0;
        let mut all_cnt: i64 = 0;
        let mut primary_last: Option<i8> = None;

        for s in selected {
            let pts: Vec<RssiBucketPoint> = if is_fast {
                expand_rssi_ring(&s.rssi_10s, s.last_10s_ms, 250)
            } else {
                expand_rssi_ring(&s.rssi_60s, s.last_60s_ms, 1000)
            };
            let mut win_min: Option<i8> = None;
            let mut win_max: Option<i8> = None;
            let mut win_sum: i64 = 0;
            let mut win_cnt: i64 = 0;
            let mut last_valid: Option<i8> = None;

            let vis_start = pts.len().saturating_sub(visible_slots);
            for p in &pts[vis_start..] {
                if let Some(val) = p.rssi {
                    last_valid = Some(val);
                    win_min = Some(win_min.map_or(val, |m| m.min(val)));
                    win_max = Some(win_max.map_or(val, |m| m.max(val)));
                    win_sum += i64::from(val);
                    win_cnt += 1;
                }
            }
            if win_cnt == 0 {
                continue;
            }

            if primary_last.is_none() {
                primary_last = Some(last_valid.unwrap_or(s.last_rssi));
            }
            if let Some(mn) = win_min {
                all_min = Some(all_min.map_or(mn, |m| m.min(mn)));
            }
            if let Some(mx) = win_max {
                all_max = Some(all_max.map_or(mx, |m| m.max(mx)));
            }
            all_sum += win_sum;
            all_cnt += win_cnt;
            let avg = (win_sum / win_cnt) as i32;

            curves.push(ScannerRssiCurve {
                gateway_key: s.gateway_key.composite().to_string(),
                color_index: curves.len(),
                points: pts,
                last_rssi: last_valid.unwrap_or(s.last_rssi),
                min_rssi: win_min.unwrap_or(s.min_rssi),
                max_rssi: win_max.unwrap_or(s.max_rssi),
                avg_rssi: avg,
            });
        }

        RssiChartSeriesPayload {
            mac: mac.to_string(),
            window_sec,
            step_ms,
            visible_slots,
            last_rssi: primary_last,
            min_rssi: all_min,
            max_rssi: all_max,
            avg_rssi: (all_cnt > 0).then(|| (all_sum / all_cnt) as i32),
            curves,
        }
    }

    pub fn build_proximity_series(
        &self,
        mac: MacAddress,
        scope: &[GatewayKey],
        cfg: ProximityConfig,
    ) -> ProximitySeriesPayload {
        let Some(entry) = self.entries.get(&mac) else {
            return evaluate_proximity_series(mac.to_string(), Vec::new(), cfg);
        };

        let sightings: Vec<&GatewaySighting> = entry
            .by_gateway
            .values()
            .filter(|s| {
                scope_matches(scope, &s.gateway_key)
                    && has_visible_rssi(&s.rssi_60s, PROX_HISTORY_SLOTS)
            })
            .collect();
        let inputs = sightings
            .into_iter()
            .map(|s| {
                (
                    s.gateway_key.composite().to_string(),
                    s.sec_history.buckets_oldest_first(),
                    s.sec_history.last_ts_ms(),
                )
            })
            .collect();
        evaluate_proximity_series(mac.to_string(), inputs, cfg)
    }

    pub fn export_snapshot(&self, scope: &[GatewayKey]) -> Vec<UniqueBeaconEntry> {
        let mut rows: Vec<UniqueBeaconEntry> = self
            .entries
            .iter()
            .filter_map(|e| {
                let v = e.value();
                if !scope.is_empty() && !scope.iter().any(|gw| v.by_gateway.contains_key(gw)) {
                    return None;
                }
                Some(v.clone())
            })
            .collect();
        rows.sort_by_key(|a| a.discovery_seq);
        rows
    }

    fn upsert_beacon(
        &self,
        gateway_key: &GatewayKey,
        frame: &MqttBleFrame44,
        decoded: &DecodedBeacon,
        now_ms: u64,
    ) -> usize {
        if !self.entries.contains_key(&frame.mac) && self.entries.len() >= self.max_unique_devices {
            self.evict_one_tiered_lru();
        }

        let decoded_batt = extract_battery_pct(decoded);
        let mut entry = self.entries.entry(frame.mac).or_insert_with(|| {
            let discovery_seq = self.next_discovery_seq.fetch_add(1, Ordering::Relaxed);
            UniqueBeaconEntry {
                discovery_seq,
                mac: frame.mac,
                primary_protocol: decoded.protocol,
                first_seen_ms: now_ms,
                last_seen_ms: now_ms,
                total_packets: 0,
                strongest_gateway: gateway_key.clone(),
                best_active_rssi: frame.rssi.0,
                battery_pct: decoded_batt,
                by_gateway: HashMap::new(),
                slots: Vec::with_capacity(2),
            }
        });

        entry.last_seen_ms = now_ms;
        entry.total_packets = entry.total_packets.saturating_add(1);
        if decoded.protocol != ProtocolKind::Raw {
            entry.primary_protocol = decoded.protocol;
        }
        if let Some(pct) = decoded_batt {
            entry.battery_pct = Some(pct);
        }

        insert_gateway_sighting_bounded(&mut entry.by_gateway, gateway_key, frame.rssi.0, now_ms);

        recompute_strongest_gateway(&mut entry, now_ms);
        upsert_protocol_slot(&mut entry.slots, gateway_key, frame, decoded, now_ms)
    }

    fn evict_one_tiered_lru(&self) {
        let mut tier1_victim: Option<(MacAddress, u64)> = None;
        let mut tier2_victim: Option<(MacAddress, u64)> = None;
        let mut fallback_victim: Option<(MacAddress, u64)> = None;

        for (checked, entry) in self.entries.iter().enumerate() {
            let v = entry.value();
            if v.primary_protocol == ProtocolKind::Raw && v.total_packets <= 1 {
                update_oldest(&mut tier1_victim, v.mac, v.last_seen_ms);
            } else if v.primary_protocol == ProtocolKind::Raw {
                update_oldest(&mut tier2_victim, v.mac, v.last_seen_ms);
            } else {
                update_oldest(&mut fallback_victim, v.mac, v.last_seen_ms);
            }
            if checked >= 128 && tier1_victim.is_some() {
                break;
            }
        }

        if let Some((mac, _)) = tier1_victim.or(tier2_victim).or(fallback_victim) {
            self.entries.remove(&mac);
        }
    }
}

fn update_oldest(slot: &mut Option<(MacAddress, u64)>, mac: MacAddress, ts: u64) {
    if slot.is_none_or(|(_, old_ts)| ts < old_ts) {
        *slot = Some((mac, ts));
    }
}

fn insert_gateway_sighting_bounded(
    by_gateway: &mut HashMap<GatewayKey, GatewaySighting>,
    gateway_key: &GatewayKey,
    rssi: i8,
    now_ms: u64,
) {
    if let Some(s) = by_gateway.get_mut(gateway_key) {
        s.update(rssi, now_ms);
        return;
    }
    if by_gateway.len() < MAX_GATEWAYS_PER_BEACON {
        by_gateway.insert(
            gateway_key.clone(),
            GatewaySighting::new(gateway_key.clone(), rssi, now_ms),
        );
        return;
    }

    let mut victim: Option<(GatewayKey, i8, u64, bool)> = None;
    for (gw, s) in by_gateway.iter() {
        let stale = now_ms.saturating_sub(s.last_seen_ms) > ACTIVE_SCANNER_WINDOW_MS;
        let replace = match &victim {
            None => true,
            Some((_, v_rssi, v_ts, v_stale)) => match (stale, *v_stale) {
                (true, false) => true,
                (false, true) => false,
                _ => s.last_rssi < *v_rssi || (s.last_rssi == *v_rssi && s.last_seen_ms < *v_ts),
            },
        };
        if replace {
            victim = Some((gw.clone(), s.last_rssi, s.last_seen_ms, stale));
        }
    }

    if let Some((v_key, v_rssi, _, v_stale)) = victim
        && (v_stale || rssi > v_rssi)
    {
        by_gateway.remove(&v_key);
        by_gateway.insert(
            gateway_key.clone(),
            GatewaySighting::new(gateway_key.clone(), rssi, now_ms),
        );
    }
}

fn recompute_strongest_gateway(entry: &mut UniqueBeaconEntry, now_ms: u64) {
    let mut best: Option<(&GatewayKey, i8)> = None;
    let mut fallback: Option<(&GatewayKey, i8)> = None;
    for (gw, sighting) in &entry.by_gateway {
        if now_ms.saturating_sub(sighting.last_seen_ms) <= ACTIVE_SCANNER_WINDOW_MS
            && best.is_none_or(|(_, r)| sighting.last_rssi > r)
        {
            best = Some((gw, sighting.last_rssi));
        }
        if fallback.is_none_or(|(_, r)| sighting.last_rssi > r) {
            fallback = Some((gw, sighting.last_rssi));
        }
    }
    if let Some((gw, rssi)) = best.or(fallback) {
        entry.strongest_gateway = gw.clone();
        entry.best_active_rssi = rssi;
    }
}

fn upsert_protocol_slot(
    slots: &mut Vec<BeaconSlotRecord>,
    gateway_key: &GatewayKey,
    frame: &MqttBleFrame44,
    decoded: &DecodedBeacon,
    now_ms: u64,
) -> usize {
    if let Some((idx, existing)) = slots
        .iter_mut()
        .enumerate()
        .find(|(_, s)| s.protocol == decoded.protocol)
    {
        existing.gateway_key = gateway_key.clone();
        existing.rssi = frame.rssi.0;
        existing.last_seen_ms = now_ms;
        existing.pkt_count = existing.pkt_count.saturating_add(1);
        existing.frame = *frame;
        existing.decoded = decoded.clone();
        return idx;
    }
    if slots.len() >= MAX_SLOTS_PER_BEACON {
        slots.remove(0);
    }
    slots.push(BeaconSlotRecord {
        protocol: decoded.protocol,
        gateway_key: gateway_key.clone(),
        rssi: frame.rssi.0,
        last_seen_ms: now_ms,
        pkt_count: 1,
        frame: *frame,
        decoded: decoded.clone(),
    });
    slots.len() - 1
}

fn build_fifo_item(
    seq: u64,
    gateway_key: &GatewayKey,
    frame: &MqttBleFrame44,
    decoded: &DecodedBeacon,
    raw_key: &CompactString,
    now_ms: u64,
) -> FifoStreamItem {
    let mac = frame.mac.to_string();
    let gw = gateway_key.composite().to_string();
    let (timestamp_ms, time_label) = format_epoch_full_ms(frame.timestamp.0, now_ms);
    let summary = decoded.summary.to_string();
    let search_blob = format!(
        "{mac} {gw} {} {} {summary}",
        decoded.protocol.code(),
        decoded.protocol_label
    )
    .to_ascii_lowercase();

    FifoStreamItem {
        seq,
        time_label,
        timestamp_ms,
        gateway_key: gw,
        mac,
        protocol: decoded.protocol.code(),
        protocol_label: decoded.protocol_label,
        vendor_class: decoded.vendor_class,
        rssi: frame.rssi.0,
        rssi_bars: rssi_bars(frame.rssi.0),
        rssi_tone: rssi_tone(frame.rssi.0),
        summary,
        pdu_label: frame.pdu_label().to_string(),
        payload_len: frame.payload_len,
        raw_key: raw_key.to_string(),
        search_blob,
    }
}

fn build_unique_view(
    entry: &UniqueBeaconEntry,
    scope: &[GatewayKey],
    expanded_macs: &std::collections::HashSet<MacAddress>,
    expanded_frames: &std::collections::HashSet<CompactString>,
    raw_open_keys: &std::collections::HashSet<CompactString>,
    now_ms: u64,
) -> UniqueBeaconView {
    let mac_str = entry.mac.to_string();
    let matching_sightings: Vec<&GatewaySighting> = entry
        .by_gateway
        .values()
        .filter(|s| scope_matches(scope, &s.gateway_key))
        .collect();
    let best_matching = matching_sightings.iter().max_by_key(|s| s.last_rssi);
    let (primary_gw, display_rssi, rate_ppm) = if scope.is_empty() {
        (
            entry.strongest_gateway.composite().to_string(),
            entry.best_active_rssi,
            entry_rate_ppm(entry, &[], now_ms),
        )
    } else if let Some(s) = best_matching {
        (
            s.gateway_key.composite().to_string(),
            s.last_rssi,
            entry_rate_ppm(entry, scope, now_ms),
        )
    } else {
        (
            entry.strongest_gateway.composite().to_string(),
            entry.best_active_rssi,
            entry_rate_ppm(entry, &[], now_ms),
        )
    };

    let extra_scanners = matching_sightings.len().saturating_sub(1);
    let card_open = expanded_macs.contains(&entry.mac);

    let mut sightings: Vec<ScannerSightingView> = if card_open {
        matching_sightings
            .into_iter()
            .map(|s| {
                let s_ppm = s.rolling_rate.rate_ppm(now_ms);
                ScannerSightingView {
                    gateway_key: s.gateway_key.composite().to_string(),
                    rssi: s.last_rssi,
                    rssi_bars: rssi_bars(s.last_rssi),
                    rssi_tone: rssi_tone(s.last_rssi),
                    avg_rssi: if s.pkt_count > 0 {
                        (s.rssi_sum / s.pkt_count as i64) as i32
                    } else {
                        i32::from(s.last_rssi)
                    },
                    rate_ppm: s_ppm,
                    rate_label: format_rate_ppm(s_ppm),
                    last_seen_ago: format_ago(now_ms.saturating_sub(s.last_seen_ms) / 1000),
                    is_strongest: s.gateway_key == entry.strongest_gateway,
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    sightings.sort_by(|a, b| a.gateway_key.cmp(&b.gateway_key));

    let slots = entry
        .slots
        .iter()
        .enumerate()
        .map(|(slot_index, s)| {
            let raw_key = compact_str::format_compact!("{mac_str}#{slot_index}");
            let raw_open = raw_open_keys.contains(&raw_key);
            let frame_open = expanded_frames.contains(&raw_key) || entry.slots.len() == 1;
            BeaconSlotView {
                slot_index,
                raw_key: raw_key.to_string(),
                protocol_code: s.protocol.code(),
                protocol_label: s.decoded.protocol_label,
                vendor_class: s.decoded.vendor_class,
                gateway_key: s.gateway_key.composite().to_string(),
                rssi: s.rssi,
                rssi_tone: rssi_tone(s.rssi),
                last_seen_ago: format_ago(now_ms.saturating_sub(s.last_seen_ms) / 1000),
                alarm_triggered: s.decoded.alarm_triggered,
                fields: if card_open {
                    s.decoded.fields.clone()
                } else {
                    Vec::new()
                },
                raw_open,
                raw_breakdown: if card_open && raw_open {
                    Some(s.frame.breakdown())
                } else {
                    None
                },
                frame_open,
            }
        })
        .collect();

    UniqueBeaconView {
        mac: mac_str,
        strongest_gateway: primary_gw,
        extra_scanners,
        rssi: display_rssi,
        rssi_bars: rssi_bars(display_rssi),
        rssi_tone: rssi_tone(display_rssi),
        frame_count: entry.slots.len(),
        rate_ppm,
        rate_label: format_rate_ppm(rate_ppm),
        last_seen_ago: format_ago(now_ms.saturating_sub(entry.last_seen_ms) / 1000),
        card_open,
        primary_vendor_class: entry.primary_protocol.vendor_class(),
        sightings,
        slots,
    }
}

pub fn entry_rate_ppm(entry: &UniqueBeaconEntry, scope: &[GatewayKey], now_ms: u64) -> u32 {
    entry
        .by_gateway
        .iter()
        .filter(|(gw, _)| scope_matches(scope, gw))
        .fold(0u32, |acc, (_, s)| {
            acc.saturating_add(s.rolling_rate.rate_ppm(now_ms))
        })
}

fn entry_matches_query(entry: &UniqueBeaconEntry, q: &str) -> bool {
    if entry.mac.to_string().to_ascii_lowercase().contains(q)
        || entry
            .strongest_gateway
            .composite()
            .to_ascii_lowercase()
            .contains(q)
    {
        return true;
    }
    if entry
        .by_gateway
        .keys()
        .any(|gw| gw.composite().to_ascii_lowercase().contains(q))
    {
        return true;
    }
    for slot in &entry.slots {
        if slot.decoded.protocol.code().contains(q)
            || slot.decoded.protocol_label.to_ascii_lowercase().contains(q)
            || slot.decoded.summary.to_ascii_lowercase().contains(q)
        {
            return true;
        }
        if let (Some(maj), Some(min)) = (slot.decoded.major, slot.decoded.minor) {
            if q.contains('-') || q.contains(':') || q.contains('/') {
                let parts: Vec<&str> = q.split(&['-', ':', '/'][..]).collect();
                if parts.len() >= 2 {
                    let q_maj = parts[0].trim().parse::<u16>().ok();
                    let q_min = parts[1].trim().parse::<u16>().ok();
                    match (q_maj, q_min) {
                        (Some(a), Some(b)) => return a == maj && b == min,
                        (Some(a), None) => return a == maj,
                        (None, Some(b)) => return b == min,
                        (None, None) => {}
                    }
                }
            } else if let Ok(n) = q.parse::<u16>()
                && (maj == n || min == n)
            {
                return true;
            }
        }
        if slot
            .decoded
            .fields
            .iter()
            .any(|f| f.value.to_ascii_lowercase().contains(q))
        {
            return true;
        }
    }
    false
}

pub const fn rssi_bars(rssi: i8) -> u8 {
    if rssi > -60 {
        4
    } else if rssi > -70 {
        3
    } else if rssi > -80 {
        2
    } else {
        1
    }
}

pub const fn rssi_tone(rssi: i8) -> &'static str {
    if rssi > -70 {
        "tone-good"
    } else if rssi > -82 {
        "tone-warn"
    } else {
        "tone-bad"
    }
}

pub fn format_local_ms(resolved_ms: u64) -> String {
    let secs = (resolved_ms / 1000) as i64;
    let nanos = ((resolved_ms % 1000) as u32) * 1_000_000;
    chrono::DateTime::from_timestamp(secs, nanos)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S.%3f")
                .to_string()
        })
        .unwrap_or_else(|| "1970-01-01 00:00:00.000".to_owned())
}

fn format_epoch_full_ms(epoch_sec: u32, now_ms: u64) -> (u64, String) {
    let now_sec = (now_ms / 1000) as i64;
    let resolved_ms = if epoch_sec > 1_000_000_000 && (now_sec - i64::from(epoch_sec)).abs() > 5 {
        u64::from(epoch_sec) * 1000 + (now_ms % 1000)
    } else {
        now_ms
    };
    let label = format_local_ms(resolved_ms);
    (resolved_ms, label)
}

struct MergedIbeaconSighting {
    last_rssi: i8,
    rssi_sum: i64,
    pkt_count: u64,
    rate_ppm: u32,
    last_seen_ms: u64,
}

struct UniqueIbeaconAcc {
    ibeacon_key: CompactString,
    uuid: String,
    major: u16,
    minor: u16,
    mac: MacAddress,
    protocol: ProtocolKind,
    battery: String,
    ranging: String,
    strongest_gateway: GatewayKey,
    last_seen_ms: u64,
    raw_key: CompactString,
    best_frame: MqttBleFrame44,
    by_gateway: HashMap<GatewayKey, MergedIbeaconSighting>,
}

fn pick_best_ibeacon_slot(entry: &UniqueBeaconEntry) -> Option<(usize, &BeaconSlotRecord)> {
    let mut best: Option<(usize, &BeaconSlotRecord, bool)> = None;
    for (idx, slot) in entry.slots.iter().enumerate() {
        if !slot.protocol.is_ibeacon()
            || slot.decoded.uuid.is_none()
            || slot.decoded.major.is_none()
            || slot.decoded.minor.is_none()
        {
            continue;
        }
        let has_batt = slot_field_value(&slot.decoded, "battery") != "-";
        let replace = match best {
            None => true,
            Some((_, prev, prev_batt)) => {
                (has_batt && !prev_batt)
                    || (has_batt == prev_batt && slot.last_seen_ms >= prev.last_seen_ms)
            }
        };
        if replace {
            best = Some((idx, slot, has_batt));
        }
    }
    best.map(|(idx, slot, _)| (idx, slot))
}

fn pick_ibeacon_field(entry: &UniqueBeaconEntry, key: &str) -> String {
    for slot in &entry.slots {
        if slot.protocol.is_ibeacon() {
            let val = slot_field_value(&slot.decoded, key);
            if val != "-" {
                return val;
            }
        }
    }
    String::from("-")
}

fn slot_field_value(decoded: &DecodedBeacon, key: &str) -> String {
    decoded
        .fields
        .iter()
        .find(|f| f.key == key)
        .map(|f| f.value.to_string())
        .unwrap_or_else(|| String::from("-"))
}

fn ibeacon_entry_matches(
    entry: &UniqueBeaconEntry,
    protocol: ProtocolKind,
    uuid: &str,
    major: u16,
    minor: u16,
    q: &str,
) -> bool {
    if uuid.to_ascii_lowercase().contains(q)
        || entry.mac.to_string().to_ascii_lowercase().contains(q)
        || protocol.label().to_ascii_lowercase().contains(q)
        || protocol.code().contains(q)
        || entry
            .strongest_gateway
            .composite()
            .to_ascii_lowercase()
            .contains(q)
        || entry
            .by_gateway
            .keys()
            .any(|gw| gw.composite().to_ascii_lowercase().contains(q))
    {
        return true;
    }
    if q.contains('-') || q.contains(':') || q.contains('/') {
        let parts: Vec<&str> = q.split(&['-', ':', '/'][..]).collect();
        if parts.len() >= 2 {
            match (
                parts[0].trim().parse::<u16>().ok(),
                parts[1].trim().parse::<u16>().ok(),
            ) {
                (Some(a), Some(b)) => return a == major && b == minor,
                (Some(a), None) => return a == major,
                (None, Some(b)) => return b == minor,
                (None, None) => {}
            }
        }
    } else if let Ok(n) = q.parse::<u16>()
        && (major == n || minor == n)
    {
        return true;
    }
    false
}

fn build_unique_ibeacon_view(
    acc: &UniqueIbeaconAcc,
    scope: &[GatewayKey],
    expanded_keys: &std::collections::HashSet<CompactString>,
    raw_open_keys: &std::collections::HashSet<CompactString>,
    now_ms: u64,
) -> UniqueIbeaconCardView {
    let matching_sightings: Vec<(&GatewayKey, &MergedIbeaconSighting)> = acc
        .by_gateway
        .iter()
        .filter(|(gw, _)| scope_matches(scope, gw))
        .collect();
    let total_rate: u32 = matching_sightings
        .iter()
        .fold(0u32, |sum, (_, s)| sum.saturating_add(s.rate_ppm));
    let best_gw = matching_sightings.iter().max_by_key(|(_, s)| s.last_rssi);
    let (primary_gw, rate_ppm) = if scope.is_empty() {
        (acc.strongest_gateway.composite().to_string(), total_rate)
    } else if let Some((gw, _)) = best_gw {
        (gw.composite().to_string(), total_rate)
    } else {
        (acc.strongest_gateway.composite().to_string(), total_rate)
    };
    let extra_scanners = matching_sightings.len().saturating_sub(1);
    let card_open = expanded_keys.contains(&acc.ibeacon_key);
    let raw_open = card_open && raw_open_keys.contains(&acc.raw_key);
    let mut sightings: Vec<ScannerSightingView> = if card_open {
        matching_sightings
            .into_iter()
            .map(|(gw, s)| ScannerSightingView {
                gateway_key: gw.composite().to_string(),
                rssi: s.last_rssi,
                rssi_bars: rssi_bars(s.last_rssi),
                rssi_tone: rssi_tone(s.last_rssi),
                avg_rssi: if s.pkt_count > 0 {
                    (s.rssi_sum / s.pkt_count as i64) as i32
                } else {
                    i32::from(s.last_rssi)
                },
                rate_ppm: s.rate_ppm,
                rate_label: format_rate_ppm(s.rate_ppm),
                last_seen_ago: format_ago(now_ms.saturating_sub(s.last_seen_ms) / 1000),
                is_strongest: *gw == acc.strongest_gateway,
            })
            .collect()
    } else {
        Vec::new()
    };
    sightings.sort_by(|a, b| a.gateway_key.cmp(&b.gateway_key));

    UniqueIbeaconCardView {
        ibeacon_key: acc.ibeacon_key.to_string(),
        uuid: acc.uuid.clone(),
        major: acc.major,
        minor: acc.minor,
        mac: acc.mac.to_string(),
        protocol_label: acc.protocol.label(),
        vendor_class: acc.protocol.vendor_class(),
        battery: acc.battery.clone(),
        ranging: acc.ranging.clone(),
        strongest_gateway: primary_gw,
        extra_scanners,
        rate_ppm,
        rate_label: format_rate_ppm(rate_ppm),
        last_seen_ago: format_ago(now_ms.saturating_sub(acc.last_seen_ms) / 1000),
        card_open,
        sightings,
        raw_key: acc.raw_key.to_string(),
        raw_open,
        raw_breakdown: if raw_open {
            Some(acc.best_frame.breakdown())
        } else {
            None
        },
    }
}
