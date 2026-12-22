use crate::telemetry::gateway_fleet::format_ago;
use crate::telemetry::proximity::{
    PROX_HISTORY_SLOTS, ProximityConfig, ProximitySeriesPayload, SecRssiHistory,
    evaluate_proximity_series,
};
use crate::telemetry::reader::fleet::ReaderSummaryView;
use crate::telemetry::reader::parser::ReaderBeaconFrame;
use crate::telemetry::realtime_metrics::{
    AnalyticsStripView, CoverageStatsView, MixItemView, NodeLoadItemView, RollingRate,
    SignalBandsBuilder, SlidingDropWindow, format_rate_ppm, pct_u8,
};
use crate::telemetry::registry::{
    CompactRssi, PinnedRawStore, RawRssiSample, RssiBucketPoint, RssiChartSeriesPayload,
    ScannerRssiCurve, expand_rssi_ring, format_local_ms, has_visible_rssi, rssi_bars, rssi_tone,
    sample_window_slot,
};
use crate::telemetry::ring_buffer::CircularRingBuffer;
use crate::telemetry::types::DropReason;
use ahash::RandomState;
use compact_str::{CompactString, format_compact};
use dashmap::DashMap;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_FIFO_TAIL: usize = 30;
const MAX_DROPPED_TAIL: usize = 10;
const ACTIVE_READER_WINDOW_MS: u64 = 5_000;
const RSSI_10S_BUCKETS: usize = 41;
const RSSI_60S_BUCKETS: usize = 61;
pub const WEAK_SIGNAL_THRESHOLD_DBM: i8 = -85;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ReaderBeaconKey {
    pub major: u16,
    pub minor: u16,
}

impl ReaderBeaconKey {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let (maj_s, min_s) = trimmed
            .split_once(':')
            .or_else(|| trimmed.split_once('/'))
            .or_else(|| trimmed.split_once('-'))?;
        let major = maj_s.trim().parse::<u16>().ok()?;
        let minor = min_s.trim().parse::<u16>().ok()?;
        Some(Self { major, minor })
    }
}

impl fmt::Display for ReaderBeaconKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.major, self.minor)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReaderFilterRules {
    pub rssi_min: i8,
    pub majors: Vec<u16>,
    pub minors: Vec<u16>,
}

impl Default for ReaderFilterRules {
    fn default() -> Self {
        Self {
            rssi_min: -100,
            majors: Vec::new(),
            minors: Vec::new(),
        }
    }
}

impl ReaderFilterRules {
    pub fn evaluate(&self, frame: &ReaderBeaconFrame) -> Result<(), DropReason> {
        if frame.rssi < self.rssi_min {
            return Err(DropReason::RssiThreshold);
        }
        if !self.majors.is_empty() && !self.majors.contains(&frame.major) {
            return Err(DropReason::MajorMinorMismatch);
        }
        if !self.minors.is_empty() && !self.minors.contains(&frame.minor) {
            return Err(DropReason::MajorMinorMismatch);
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct ReaderSighting {
    pub reader_code: CompactString,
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

impl ReaderSighting {
    fn new(reader_code: CompactString, rssi: i8, now_ms: u64) -> Self {
        let mut rolling_rate = RollingRate::default();
        rolling_rate.record(now_ms);
        let mut s = Self {
            reader_code,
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

#[derive(Clone, Debug)]
pub struct ReaderUniqueEntry {
    pub discovery_seq: u64,
    pub key: ReaderBeaconKey,
    pub first_seen_ms: u64,
    pub last_seen_ms: u64,
    pub total_packets: u64,
    pub strongest_reader: CompactString,
    pub best_active_rssi: i8,
    pub by_reader: HashMap<CompactString, ReaderSighting>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReaderFifoItem {
    pub seq: u64,
    pub time_label: String,
    pub reader_code: String,
    pub major: u16,
    pub minor: u16,
    pub rssi: i8,
    pub rssi_bars: u8,
    pub rssi_tone: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReaderSightingView {
    pub reader_code: String,
    pub rssi: i8,
    pub rssi_bars: u8,
    pub rssi_tone: &'static str,
    pub avg_rssi: i32,
    pub min_rssi: i8,
    pub max_rssi: i8,
    pub rate_ppm: u32,
    pub rate_label: String,
    pub last_seen_ago: String,
    pub is_strongest: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReaderUniqueView {
    pub beacon_key: String,
    pub major: u16,
    pub minor: u16,
    pub strongest_reader: String,
    pub extra_readers: usize,
    pub rssi: i8,
    pub rssi_bars: u8,
    pub rssi_tone: &'static str,
    pub min_rssi: i8,
    pub max_rssi: i8,
    pub avg_rssi: i32,
    pub rate_ppm: u32,
    pub rate_label: String,
    pub last_seen_ago: String,
    pub card_open: bool,
    pub sightings: Vec<ReaderSightingView>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReaderDroppedItem {
    pub seq: u64,
    pub time_label: String,
    pub reader_code: String,
    pub major_minor: String,
    pub rssi: i8,
    pub reason: DropReason,
    pub reason_label: &'static str,
    pub detail: CompactString,
}

pub const READER_DROP_REASONS: [DropReason; 5] = [
    DropReason::RssiThreshold,
    DropReason::MajorMinorMismatch,
    DropReason::RateBufferOverflow,
    DropReason::MalformedFrame,
    DropReason::TopicAnomaly,
];

pub const fn reader_drop_label(reason: DropReason) -> &'static str {
    match reason {
        DropReason::RssiThreshold => "RSSI Threshold",
        DropReason::MajorMinorMismatch => "Major / Minor",
        DropReason::RateBufferOverflow => "Rate / Queue Cap",
        DropReason::MalformedFrame => "Payload < 34B",
        DropReason::TopicAnomaly => "Reader / Topic",
        _ => reason.label(),
    }
}

pub struct ReaderUniqueQuery<'a> {
    pub scope: Option<&'a str>,
    pub search: &'a str,
    pub page: u32,
    pub per_page: usize,
    pub expanded_keys: &'a HashSet<ReaderBeaconKey>,
    pub now_ms: u64,
}

pub struct ReaderDropRecord<'a> {
    pub reader_code: &'a str,
    pub major: Option<u16>,
    pub minor: Option<u16>,
    pub rssi: i8,
    pub reason: DropReason,
    pub detail: CompactString,
    pub now_ms: u64,
}

pub struct ReaderBeaconRegistry {
    entries: DashMap<ReaderBeaconKey, ReaderUniqueEntry, RandomState>,
    fifo_tail: Mutex<CircularRingBuffer<ReaderFifoItem>>,
    dropped_tail: Mutex<CircularRingBuffer<ReaderDroppedItem>>,
    pinned_raw: PinnedRawStore<ReaderBeaconKey>,
    global_drops: SlidingDropWindow,
    total_received: AtomicU64,
    total_accepted: AtomicU64,
    seq_counter: AtomicU64,
    next_discovery_seq: AtomicU64,
    max_unique_devices: usize,
}

impl ReaderBeaconRegistry {
    pub fn new(max_unique_devices: usize) -> Self {
        Self {
            entries: DashMap::with_capacity_and_hasher(128, RandomState::new()),
            fifo_tail: Mutex::new(CircularRingBuffer::new(MAX_FIFO_TAIL)),
            dropped_tail: Mutex::new(CircularRingBuffer::new(MAX_DROPPED_TAIL)),
            pinned_raw: PinnedRawStore::new(),
            global_drops: SlidingDropWindow::default(),
            total_received: AtomicU64::new(0),
            total_accepted: AtomicU64::new(0),
            seq_counter: AtomicU64::new(0),
            next_discovery_seq: AtomicU64::new(0),
            max_unique_devices: max_unique_devices.max(32),
        }
    }

    pub fn pin_raw_rssi(&self, key: ReaderBeaconKey) {
        self.pinned_raw.pin(key);
    }

    pub fn unpin_raw_rssi(&self, key: ReaderBeaconKey) {
        self.pinned_raw.unpin(key);
    }

    pub fn snapshot_raw_rssi(
        &self,
        key: ReaderBeaconKey,
        window_sec: u8,
        scope: Option<&str>,
        overlay_all: bool,
        now_ms: u64,
    ) -> Vec<RawRssiSample> {
        match (overlay_all, scope) {
            (true, _) => self
                .pinned_raw
                .snapshot_window(key, now_ms, window_sec, |_| true),
            (false, Some(code)) => self
                .pinned_raw
                .snapshot_window(key, now_ms, window_sec, |s| s.node_id.as_str() == code),
            (false, None) => {
                let all = self
                    .pinned_raw
                    .snapshot_window(key, now_ms, window_sec, |_| true);
                if all.is_empty() {
                    return all;
                }
                let target = self
                    .entries
                    .get(&key)
                    .map(|e| e.strongest_reader.clone())
                    .filter(|strong| all.iter().any(|s| s.node_id == strong))
                    .or_else(|| all.last().map(|s| s.node_id.clone()));
                match target {
                    Some(code) => all.into_iter().filter(|s| s.node_id == code).collect(),
                    None => all,
                }
            }
        }
    }

    pub fn record_received(&self) {
        self.total_received.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_drop_counter_only(&self, reason: DropReason, now_ms: u64) {
        self.global_drops.record(reason, 1, now_ms);
    }

    pub fn record_dropped(&self, rec: ReaderDropRecord<'_>) {
        self.global_drops.record(rec.reason, 1, rec.now_ms);
        let seq = self.seq_counter.fetch_add(1, Ordering::Relaxed) + 1;
        let major_minor = match (rec.major, rec.minor) {
            (Some(maj), Some(min)) => format!("{maj}:{min}"),
            _ => String::from("-"),
        };
        let item = ReaderDroppedItem {
            seq,
            time_label: format_local_ms(rec.now_ms),
            reader_code: if rec.reader_code.is_empty() {
                String::from("-")
            } else {
                rec.reader_code.to_owned()
            },
            major_minor,
            rssi: rec.rssi,
            reason: rec.reason,
            reason_label: reader_drop_label(rec.reason),
            detail: rec.detail,
        };
        self.dropped_tail.lock().push(item);
    }

    pub fn record_accepted(&self, frame: &ReaderBeaconFrame, now_ms: u64) {
        self.total_accepted.fetch_add(1, Ordering::Relaxed);
        let key = ReaderBeaconKey {
            major: frame.major,
            minor: frame.minor,
        };
        if !self.entries.contains_key(&key) && self.entries.len() >= self.max_unique_devices {
            self.evict_oldest();
        }

        let seq = self.seq_counter.fetch_add(1, Ordering::Relaxed) + 1;
        let fifo_item = ReaderFifoItem {
            seq,
            time_label: format_local_ms(now_ms),
            reader_code: frame.reader_code.to_string(),
            major: frame.major,
            minor: frame.minor,
            rssi: frame.rssi,
            rssi_bars: rssi_bars(frame.rssi),
            rssi_tone: rssi_tone(frame.rssi),
        };
        self.fifo_tail.lock().push(fifo_item);

        let mut entry = self.entries.entry(key).or_insert_with(|| {
            let discovery_seq = self.next_discovery_seq.fetch_add(1, Ordering::Relaxed) + 1;
            let mut by_reader = HashMap::new();
            by_reader.insert(
                frame.reader_code.clone(),
                ReaderSighting::new(frame.reader_code.clone(), frame.rssi, now_ms),
            );
            ReaderUniqueEntry {
                discovery_seq,
                key,
                first_seen_ms: now_ms,
                last_seen_ms: now_ms,
                total_packets: 0,
                strongest_reader: frame.reader_code.clone(),
                best_active_rssi: frame.rssi,
                by_reader,
            }
        });

        entry.last_seen_ms = now_ms;
        entry.total_packets = entry.total_packets.saturating_add(1);

        if let Some(sighting) = entry.by_reader.get_mut(&frame.reader_code) {
            sighting.update(frame.rssi, now_ms);
        } else {
            entry.by_reader.insert(
                frame.reader_code.clone(),
                ReaderSighting::new(frame.reader_code.clone(), frame.rssi, now_ms),
            );
        }

        self.pinned_raw
            .record(key, frame.reader_code.clone(), frame.rssi, now_ms);

        recompute_strongest_reader(&mut entry, now_ms);
    }

    pub fn sample_rssi_tick(&self, tick_250: u64, now_ms: u64) {
        let do_1s = tick_250.is_multiple_of(4);
        for mut entry in self.entries.iter_mut() {
            for sighting in entry.by_reader.values_mut() {
                sighting.sample_250ms(now_ms);
                if do_1s {
                    sighting.sample_1s(now_ms);
                }
            }
        }
    }

    pub fn evict_stale_beacons(&self, now_ms: u64, stale_ttl_ms: u64) -> usize {
        let mut stale_keys = Vec::new();
        for entry in self.entries.iter() {
            if now_ms.saturating_sub(entry.last_seen_ms) >= stale_ttl_ms {
                stale_keys.push(*entry.key());
            }
        }
        let mut removed = 0usize;
        for key in stale_keys {
            if let Some((_, entry)) = self.entries.remove_if(&key, |_, e| {
                now_ms.saturating_sub(e.last_seen_ms) >= stale_ttl_ms
            }) {
                let _ = entry;
                removed += 1;
            }
        }
        removed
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

    pub fn active_5s_count(&self, scope: Option<&str>, now_ms: u64) -> usize {
        self.entries
            .iter()
            .filter(|entry| {
                let last_ms = match scope {
                    None => entry.last_seen_ms,
                    Some(code) => match entry.by_reader.get(code) {
                        Some(s) => s.last_seen_ms,
                        None => return false,
                    },
                };
                now_ms.saturating_sub(last_ms) <= ACTIVE_READER_WINDOW_MS
            })
            .count()
    }

    pub fn analytics_snapshot(
        &self,
        scope: Option<&str>,
        readers: &[ReaderSummaryView],
        now_ms: u64,
    ) -> AnalyticsStripView {
        let mut bands = SignalBandsBuilder::default();
        let mut major_counts: HashMap<u16, usize> = HashMap::new();
        let mut single_cnt = 0usize;
        let mut multi_cnt = 0usize;
        let mut active_5s = 0usize;

        for entry in self.entries.iter() {
            let v = entry.value();
            let (rssi, seen_ms) = match scope {
                None => (v.best_active_rssi, v.last_seen_ms),
                Some(code) => match v.by_reader.get(code) {
                    Some(s) => (s.last_rssi, s.last_seen_ms),
                    None => continue,
                },
            };
            bands.push(rssi);
            if now_ms.saturating_sub(seen_ms) <= ACTIVE_READER_WINDOW_MS {
                active_5s += 1;
            }
            *major_counts.entry(v.key.major).or_insert(0) += 1;
            if v.by_reader.len() >= 2 {
                multi_cnt += 1;
            } else {
                single_cnt += 1;
            }
        }

        let bands_view = bands.finish();
        let mut ranked_majors: Vec<(u16, usize)> = major_counts.into_iter().collect();
        ranked_majors.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let mut mix_items: Vec<MixItemView> = Vec::with_capacity(5);
        let palette = ["bar-apple", "bar-eddy", "bar-moko", "bar-minew"];
        let mut shown_total = 0usize;
        for (idx, (maj, count)) in ranked_majors.iter().take(4).enumerate() {
            shown_total += *count;
            mix_items.push(MixItemView {
                label: format!("Major {maj}"),
                bar_class: palette[idx],
                count: *count,
                pct: pct_u8(*count, bands_view.total),
            });
        }
        let other = bands_view.total.saturating_sub(shown_total);
        if other > 0 {
            mix_items.push(MixItemView {
                label: String::from("Other"),
                bar_class: "bar-raw",
                count: other,
                pct: pct_u8(other, bands_view.total),
            });
        }

        let total_pps: u64 = readers
            .iter()
            .filter(|r| scope.is_none_or(|c| r.reader_code == c))
            .map(|r| r.current_pps)
            .sum();
        let mut sorted_readers: Vec<&ReaderSummaryView> = readers
            .iter()
            .filter(|r| scope.is_none_or(|c| r.reader_code == c))
            .collect();
        sorted_readers.sort_by_key(|r| std::cmp::Reverse(r.current_pps));
        let top_nodes: Vec<NodeLoadItemView> = sorted_readers
            .into_iter()
            .take(3)
            .map(|r| NodeLoadItemView {
                name: r.reader_code.clone(),
                pps: r.current_pps,
                pct: pct_u8(r.current_pps as usize, total_pps as usize),
                beacons: r.active_beacons,
                status: r.status,
            })
            .collect();

        AnalyticsStripView {
            bands: bands_view,
            mix_title: "Major Groups",
            mix_empty: "No active Major groups in current scope",
            mix_items,
            fleet_title: "Reader Coverage & Load (60s)",
            fleet_empty: "No active readers reporting",
            coverage: CoverageStatsView::from_counts(single_cnt, multi_cnt, active_5s),
            top_nodes,
        }
    }

    pub fn unique_count(&self, scope: Option<&str>) -> usize {
        match scope {
            None => self.entries.len(),
            Some(code) => self
                .entries
                .iter()
                .filter(|e| e.by_reader.contains_key(code))
                .count(),
        }
    }

    pub fn avg_rssi(&self, scope: Option<&str>) -> Option<i32> {
        let mut sum: i64 = 0;
        let mut cnt: i64 = 0;
        for entry in self.entries.iter() {
            match scope {
                None => {
                    sum += i64::from(entry.best_active_rssi);
                    cnt += 1;
                }
                Some(code) => {
                    if let Some(s) = entry.by_reader.get(code) {
                        sum += i64::from(s.last_rssi);
                        cnt += 1;
                    }
                }
            }
        }
        (cnt > 0).then(|| (sum / cnt) as i32)
    }

    pub fn weak_signal_count(&self, scope: Option<&str>, threshold_dbm: i8) -> usize {
        self.entries
            .iter()
            .filter(|entry| {
                let rssi = match scope {
                    None => Some(entry.best_active_rssi),
                    Some(code) => entry.by_reader.get(code).map(|s| s.last_rssi),
                };
                rssi.is_some_and(|r| r <= threshold_dbm)
            })
            .count()
    }

    pub fn contains_key_in_scope(&self, key: ReaderBeaconKey, scope: Option<&str>) -> bool {
        let Some(entry) = self.entries.get(&key) else {
            return false;
        };
        match scope {
            None => true,
            Some(code) => entry.by_reader.contains_key(code),
        }
    }

    pub fn first_key_in_scope(&self, scope: Option<&str>) -> Option<ReaderBeaconKey> {
        let mut best: Option<(u64, ReaderBeaconKey)> = None;
        for entry in self.entries.iter() {
            if let Some(code) = scope
                && !entry.by_reader.contains_key(code)
            {
                continue;
            }
            if best.is_none_or(|(seq, _)| entry.discovery_seq < seq) {
                best = Some((entry.discovery_seq, entry.key));
            }
        }
        best.map(|(_, k)| k)
    }

    pub fn fifo_snapshot(
        &self,
        scope: Option<&str>,
        search: &str,
        limit: usize,
    ) -> Vec<ReaderFifoItem> {
        let q = search.trim().to_ascii_lowercase();
        let guard = self.fifo_tail.lock();
        guard
            .iter_newest_first()
            .into_iter()
            .filter(|item| {
                if let Some(code) = scope
                    && item.reader_code != code
                {
                    return false;
                }
                q.is_empty() || fifo_matches_query(item, &q)
            })
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn dropped_snapshot(
        &self,
        scope: Option<&str>,
        reason_code: Option<u8>,
        search: &str,
        limit: usize,
    ) -> Vec<ReaderDroppedItem> {
        let q = search.trim().to_ascii_lowercase();
        let guard = self.dropped_tail.lock();
        guard
            .iter_newest_first()
            .into_iter()
            .filter(|item| {
                if let Some(code) = scope
                    && item.reader_code != code
                {
                    return false;
                }
                if let Some(rc) = reason_code
                    && item.reason.code() != rc
                {
                    return false;
                }
                q.is_empty()
                    || item.reader_code.to_ascii_lowercase().contains(&q)
                    || item.major_minor.contains(&q)
                    || item.reason_label.to_ascii_lowercase().contains(&q)
                    || item.detail.to_ascii_lowercase().contains(&q)
            })
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn list_beacon_options(
        &self,
        scope: Option<&str>,
        query: &str,
    ) -> Vec<(String, String, i8)> {
        let q = query.trim().to_ascii_lowercase();
        let mut items: Vec<(u64, String, String, i8)> = self
            .entries
            .iter()
            .filter_map(|e| {
                let rssi = match scope {
                    Some(code) => e.by_reader.get(code).map(|s| s.last_rssi)?,
                    None => e.best_active_rssi,
                };
                let label = e.key.to_string();
                let desc = format_compact!("M{} · m{}", e.key.major, e.key.minor);
                if !q.is_empty()
                    && !label.contains(&q)
                    && !desc.to_ascii_lowercase().contains(&q)
                    && !e.strongest_reader.to_ascii_lowercase().contains(&q)
                {
                    return None;
                }
                Some((e.discovery_seq, label, desc.to_string(), rssi))
            })
            .collect();
        items.sort_by_key(|a| a.0);
        items
            .into_iter()
            .take(40)
            .map(|(_, k, desc, rssi)| (k, desc, rssi))
            .collect()
    }

    pub fn query_unique_page(
        &self,
        query: ReaderUniqueQuery<'_>,
    ) -> (Vec<ReaderUniqueView>, usize, u32, u32) {
        let q = query.search.trim().to_ascii_lowercase();
        let mut matching: Vec<ReaderUniqueEntry> = self
            .entries
            .iter()
            .filter_map(|e| {
                if let Some(code) = query.scope
                    && !e.by_reader.contains_key(code)
                {
                    return None;
                }
                if !q.is_empty() && !entry_matches_query(&e, &q) {
                    return None;
                }
                Some(e.value().clone())
            })
            .collect();

        matching.sort_by_key(|a| a.discovery_seq);
        let total = matching.len();
        let per_page = query.per_page.max(1);
        let total_pages = total.div_ceil(per_page).max(1) as u32;
        let current_page = query.page.clamp(1, total_pages);
        let start = (current_page as usize - 1) * per_page;

        let page_items = matching
            .into_iter()
            .skip(start)
            .take(per_page)
            .map(|entry| build_unique_view(&entry, query.scope, query.expanded_keys, query.now_ms))
            .collect();

        (page_items, total, current_page, total_pages)
    }

    pub fn build_rssi_series(
        &self,
        key: ReaderBeaconKey,
        window_sec: u8,
        scope: Option<&str>,
        overlay_all: bool,
    ) -> RssiChartSeriesPayload {
        let is_fast = window_sec <= 10;
        let step_ms = if is_fast { 250 } else { 1000 };
        let visible_slots = if is_fast { 40 } else { 60 };

        let Some(entry) = self.entries.get(&key) else {
            return RssiChartSeriesPayload {
                mac: key.to_string(),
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

        let mut sightings: Vec<&ReaderSighting> = entry
            .by_reader
            .values()
            .filter(|s| {
                let ring = if is_fast { &s.rssi_10s } else { &s.rssi_60s };
                has_visible_rssi(ring, visible_slots)
            })
            .collect();
        let mut selected: Vec<&ReaderSighting> = match (overlay_all, scope) {
            (false, Some(code)) => sightings
                .into_iter()
                .filter(|s| s.reader_code == code)
                .take(1)
                .collect(),
            (false, None) => {
                if let Some(strong) = sightings
                    .iter()
                    .copied()
                    .find(|s| s.reader_code == entry.strongest_reader)
                {
                    vec![strong]
                } else {
                    sightings
                        .into_iter()
                        .max_by_key(|s| s.last_seen_ms)
                        .into_iter()
                        .collect()
                }
            }
            (true, _) => {
                sightings.sort_by_key(|a| {
                    (
                        std::cmp::Reverse(a.last_rssi),
                        std::cmp::Reverse(a.pkt_count),
                        a.reader_code.clone(),
                    )
                });
                sightings.into_iter().take(5).collect()
            }
        };
        selected.sort_by(|a, b| a.reader_code.cmp(&b.reader_code));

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
                gateway_key: s.reader_code.to_string(),
                color_index: curves.len(),
                points: pts,
                last_rssi: last_valid.unwrap_or(s.last_rssi),
                min_rssi: win_min.unwrap_or(s.min_rssi),
                max_rssi: win_max.unwrap_or(s.max_rssi),
                avg_rssi: avg,
            });
        }

        RssiChartSeriesPayload {
            mac: key.to_string(),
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
        key: ReaderBeaconKey,
        scope: Option<&str>,
        overlay_all: bool,
        cfg: ProximityConfig,
    ) -> ProximitySeriesPayload {
        let Some(entry) = self.entries.get(&key) else {
            return evaluate_proximity_series(key.to_string(), Vec::new(), cfg);
        };

        let sightings: Vec<&ReaderSighting> = entry
            .by_reader
            .values()
            .filter(|s| has_visible_rssi(&s.rssi_60s, PROX_HISTORY_SLOTS))
            .collect();
        let selected: Vec<&ReaderSighting> = match (overlay_all, scope) {
            (false, Some(code)) => sightings
                .into_iter()
                .filter(|s| s.reader_code == code)
                .take(1)
                .collect(),
            (false, None) => {
                if let Some(strong) = sightings
                    .iter()
                    .copied()
                    .find(|s| s.reader_code == entry.strongest_reader)
                {
                    vec![strong]
                } else {
                    sightings
                        .into_iter()
                        .max_by_key(|s| s.last_seen_ms)
                        .into_iter()
                        .collect()
                }
            }
            (true, _) => sightings,
        };

        let inputs = selected
            .into_iter()
            .map(|s| {
                (
                    s.reader_code.to_string(),
                    s.sec_history.buckets_oldest_first(),
                    s.sec_history.last_ts_ms(),
                )
            })
            .collect();
        evaluate_proximity_series(key.to_string(), inputs, cfg)
    }

    pub fn export_snapshot(&self, scope: Option<&str>) -> Vec<ReaderUniqueEntry> {
        let mut out: Vec<ReaderUniqueEntry> = self
            .entries
            .iter()
            .filter_map(|e| {
                if let Some(code) = scope
                    && !e.by_reader.contains_key(code)
                {
                    return None;
                }
                Some(e.value().clone())
            })
            .collect();
        out.sort_by_key(|a| a.discovery_seq);
        out
    }

    pub fn reset_view_state(&self) {
        self.entries.clear();
        self.fifo_tail.lock().clear();
        self.dropped_tail.lock().clear();
        self.pinned_raw.clear_samples();
        self.global_drops.reset();
        self.total_received.store(0, Ordering::Relaxed);
        self.total_accepted.store(0, Ordering::Relaxed);
    }

    fn evict_oldest(&self) {
        let oldest = self
            .entries
            .iter()
            .min_by_key(|e| e.last_seen_ms)
            .map(|e| *e.key());
        if let Some(key) = oldest {
            self.entries.remove(&key);
        }
    }
}

fn recompute_strongest_reader(entry: &mut ReaderUniqueEntry, now_ms: u64) {
    let mut best_active: Option<(&CompactString, i8)> = None;
    let mut best_any: Option<(&CompactString, i8)> = None;

    for (code, s) in &entry.by_reader {
        let is_fresh = now_ms.saturating_sub(s.last_seen_ms) <= ACTIVE_READER_WINDOW_MS;
        if is_fresh && best_active.is_none_or(|(_, r)| s.last_rssi > r) {
            best_active = Some((code, s.last_rssi));
        }
        if best_any.is_none_or(|(_, r)| s.last_rssi > r) {
            best_any = Some((code, s.last_rssi));
        }
    }

    if let Some((code, rssi)) = best_active.or(best_any) {
        entry.strongest_reader = code.clone();
        entry.best_active_rssi = rssi;
    }
}

fn build_unique_view(
    entry: &ReaderUniqueEntry,
    scope: Option<&str>,
    expanded_keys: &HashSet<ReaderBeaconKey>,
    now_ms: u64,
) -> ReaderUniqueView {
    let (primary_reader, display_rssi, rate_ppm, min_r, max_r, avg_r) = match scope {
        Some(code) => {
            if let Some(s) = entry.by_reader.get(code) {
                let avg = if s.pkt_count > 0 {
                    (s.rssi_sum / s.pkt_count as i64) as i32
                } else {
                    i32::from(s.last_rssi)
                };
                (
                    code.to_owned(),
                    s.last_rssi,
                    s.rolling_rate.rate_ppm(now_ms),
                    s.min_rssi,
                    s.max_rssi,
                    avg,
                )
            } else {
                agg_entry_stats(entry, now_ms)
            }
        }
        None => agg_entry_stats(entry, now_ms),
    };

    let extra_readers = if scope.is_some() {
        0
    } else {
        entry.by_reader.len().saturating_sub(1)
    };
    let card_open = expanded_keys.contains(&entry.key);

    let mut sightings: Vec<ReaderSightingView> = if card_open {
        entry
            .by_reader
            .values()
            .map(|s| {
                let s_ppm = s.rolling_rate.rate_ppm(now_ms);
                ReaderSightingView {
                    reader_code: s.reader_code.to_string(),
                    rssi: s.last_rssi,
                    rssi_bars: rssi_bars(s.last_rssi),
                    rssi_tone: rssi_tone(s.last_rssi),
                    avg_rssi: if s.pkt_count > 0 {
                        (s.rssi_sum / s.pkt_count as i64) as i32
                    } else {
                        i32::from(s.last_rssi)
                    },
                    min_rssi: s.min_rssi,
                    max_rssi: s.max_rssi,
                    rate_ppm: s_ppm,
                    rate_label: format_rate_ppm(s_ppm),
                    last_seen_ago: format_ago(now_ms.saturating_sub(s.last_seen_ms) / 1000),
                    is_strongest: s.reader_code == entry.strongest_reader,
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    sightings.sort_by(|a, b| a.reader_code.cmp(&b.reader_code));

    ReaderUniqueView {
        beacon_key: entry.key.to_string(),
        major: entry.key.major,
        minor: entry.key.minor,
        strongest_reader: primary_reader,
        extra_readers,
        rssi: display_rssi,
        rssi_bars: rssi_bars(display_rssi),
        rssi_tone: rssi_tone(display_rssi),
        min_rssi: min_r,
        max_rssi: max_r,
        avg_rssi: avg_r,
        rate_ppm,
        rate_label: format_rate_ppm(rate_ppm),
        last_seen_ago: format_ago(now_ms.saturating_sub(entry.last_seen_ms) / 1000),
        card_open,
        sightings,
    }
}

pub fn entry_rate_ppm(entry: &ReaderUniqueEntry, scope: Option<&str>, now_ms: u64) -> u32 {
    match scope {
        Some(code) => entry
            .by_reader
            .get(code)
            .map(|s| s.rolling_rate.rate_ppm(now_ms))
            .unwrap_or(0),
        None => entry.by_reader.values().fold(0u32, |acc, s| {
            acc.saturating_add(s.rolling_rate.rate_ppm(now_ms))
        }),
    }
}

fn agg_entry_stats(entry: &ReaderUniqueEntry, now_ms: u64) -> (String, i8, u32, i8, i8, i32) {
    let mut min_r = i8::MAX;
    let mut max_r = i8::MIN;
    let mut sum: i64 = 0;
    let mut cnt: u64 = 0;
    let mut rate_ppm: u32 = 0;
    for s in entry.by_reader.values() {
        min_r = min_r.min(s.min_rssi);
        max_r = max_r.max(s.max_rssi);
        sum += s.rssi_sum;
        cnt += s.pkt_count;
        rate_ppm = rate_ppm.saturating_add(s.rolling_rate.rate_ppm(now_ms));
    }
    let avg = if cnt > 0 {
        (sum / cnt as i64) as i32
    } else {
        i32::from(entry.best_active_rssi)
    };
    (
        entry.strongest_reader.to_string(),
        entry.best_active_rssi,
        rate_ppm,
        if min_r == i8::MAX {
            entry.best_active_rssi
        } else {
            min_r
        },
        if max_r == i8::MIN {
            entry.best_active_rssi
        } else {
            max_r
        },
        avg,
    )
}

fn fifo_matches_query(item: &ReaderFifoItem, q: &str) -> bool {
    if item.reader_code.to_ascii_lowercase().contains(q) {
        return true;
    }
    let key_str = format!("{}:{}", item.major, item.minor);
    if key_str.contains(q) {
        return true;
    }
    if let Some(parsed) = ReaderBeaconKey::parse(q) {
        return parsed.major == item.major && parsed.minor == item.minor;
    }
    if let Ok(num) = q.parse::<u16>() {
        return item.major == num || item.minor == num;
    }
    false
}

fn entry_matches_query(entry: &ReaderUniqueEntry, q: &str) -> bool {
    if entry.key.to_string().contains(q)
        || entry.strongest_reader.to_ascii_lowercase().contains(q)
        || entry
            .by_reader
            .keys()
            .any(|code| code.to_ascii_lowercase().contains(q))
    {
        return true;
    }
    if let Some(parsed) = ReaderBeaconKey::parse(q) {
        return parsed == entry.key;
    }
    if let Ok(num) = q.parse::<u16>() {
        return entry.key.major == num || entry.key.minor == num;
    }
    false
}
