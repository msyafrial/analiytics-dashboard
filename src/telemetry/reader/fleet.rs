use crate::telemetry::gateway_fleet::{GatewayStatus, TokenBucket, format_ago};
use crate::telemetry::realtime_metrics::{SlidingDropWindow, Window60sStats};
use crate::telemetry::types::DropReason;
use ahash::RandomState;
use compact_str::CompactString;
use dashmap::DashMap;
use parking_lot::RwLock;
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug)]
pub struct ReaderRuntimeState {
    pub reader_code: CompactString,
    pub status: RwLock<GatewayStatus>,
    pub last_seen_ms: AtomicU64,
    pub last_hb_ms: AtomicU64,
    pub total_packets: AtomicU64,
    pub accepted_packets: AtomicU64,
    pub current_pps: AtomicU64,
    pub peak_pps: AtomicU64,
    pub peak_pps_60s: AtomicU64,
    pub accepted_60s: AtomicU64,
    pub dropped_60s: AtomicU64,
    pub total_60s: AtomicU64,
    pub active_beacons: AtomicU64,
    pub drops: SlidingDropWindow,
    pub bucket: TokenBucket,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReaderSummaryView {
    pub reader_code: String,
    pub status: &'static str,
    pub last_hb_ago: String,
    pub last_seen_ago: String,
    pub current_pps: u64,
    pub peak_pps: u64,
    pub peak_pps_60s: u64,
    pub accepted_packets: u64,
    pub dropped_packets: u64,
    pub total_packets: u64,
    pub accepted_60s: u64,
    pub dropped_60s: u64,
    pub accept_pct_label: String,
    pub accept_pct_tone: &'static str,
    pub active_beacons: u64,
}

pub struct ReaderFleet {
    readers: DashMap<CompactString, ReaderRuntimeState, RandomState>,
    max_readers: usize,
    rate_limit_pps: u32,
}

impl ReaderFleet {
    pub fn new(max_readers: usize, rate_limit_pps: u32) -> Self {
        Self {
            readers: DashMap::with_capacity_and_hasher(64, RandomState::new()),
            max_readers: max_readers.max(1),
            rate_limit_pps: rate_limit_pps.max(100),
        }
    }

    pub fn ensure_reader(&self, reader_code: &str, now_ms: u64) -> bool {
        if let Some(entry) = self.readers.get(reader_code) {
            entry.last_seen_ms.store(now_ms, Ordering::Relaxed);
            let mut st = entry.status.write();
            if *st != GatewayStatus::Online {
                *st = GatewayStatus::Online;
            }
            return true;
        }
        if self.readers.len() >= self.max_readers {
            return false;
        }
        let code = CompactString::from(reader_code);
        self.readers
            .entry(code.clone())
            .or_insert_with(|| ReaderRuntimeState {
                reader_code: code,
                status: RwLock::new(GatewayStatus::Online),
                last_seen_ms: AtomicU64::new(now_ms),
                last_hb_ms: AtomicU64::new(0),
                total_packets: AtomicU64::new(0),
                accepted_packets: AtomicU64::new(0),
                current_pps: AtomicU64::new(0),
                peak_pps: AtomicU64::new(0),
                peak_pps_60s: AtomicU64::new(0),
                accepted_60s: AtomicU64::new(0),
                dropped_60s: AtomicU64::new(0),
                total_60s: AtomicU64::new(0),
                active_beacons: AtomicU64::new(0),
                drops: SlidingDropWindow::default(),
                bucket: TokenBucket::new(self.rate_limit_pps, now_ms),
            });
        true
    }

    pub fn record_heartbeat(&self, reader_code: &str, now_ms: u64) {
        if !self.ensure_reader(reader_code, now_ms) {
            return;
        }
        if let Some(entry) = self.readers.get(reader_code) {
            entry.last_hb_ms.store(now_ms, Ordering::Relaxed);
            entry.last_seen_ms.store(now_ms, Ordering::Relaxed);
            *entry.status.write() = GatewayStatus::Online;
        }
    }

    pub fn allow_packet(&self, reader_code: &str, now_ms: u64) -> bool {
        let Some(entry) = self.readers.get(reader_code) else {
            return false;
        };
        entry.total_packets.fetch_add(1, Ordering::Relaxed);
        if entry.bucket.try_consume(1, now_ms) {
            true
        } else {
            entry
                .drops
                .record(DropReason::RateBufferOverflow, 1, now_ms);
            false
        }
    }

    pub fn record_accepted(&self, reader_code: &str) {
        if let Some(entry) = self.readers.get(reader_code) {
            entry.accepted_packets.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn record_drop(&self, reader_code: &str, reason: DropReason, now_ms: u64) {
        if let Some(entry) = self.readers.get(reader_code) {
            entry.drops.record(reason, 1, now_ms);
        }
    }

    pub fn update_rate_snapshot(
        &self,
        reader_code: &str,
        current_pps: u64,
        active_beacons: u64,
        win: Window60sStats,
    ) {
        if let Some(entry) = self.readers.get(reader_code) {
            entry.current_pps.store(current_pps, Ordering::Relaxed);
            entry
                .active_beacons
                .store(active_beacons, Ordering::Relaxed);
            entry
                .peak_pps_60s
                .store(win.peak_pps_60s, Ordering::Relaxed);
            entry
                .accepted_60s
                .store(win.accepted_60s, Ordering::Relaxed);
            entry.dropped_60s.store(win.dropped_60s, Ordering::Relaxed);
            entry.total_60s.store(win.total_60s, Ordering::Relaxed);
            let mut prev = entry.peak_pps.load(Ordering::Relaxed);
            while current_pps > prev {
                match entry.peak_pps.compare_exchange_weak(
                    prev,
                    current_pps,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break,
                    Err(actual) => prev = actual,
                }
            }
        }
    }

    pub fn watchdog_tick(&self, stale_after_ms: u64, now_ms: u64) {
        let offline_after_ms = stale_after_ms.saturating_mul(2);
        for entry in self.readers.iter() {
            let last_hb = entry.last_hb_ms.load(Ordering::Relaxed);
            let last_seen = entry.last_seen_ms.load(Ordering::Relaxed);
            let ref_ms = last_hb.max(last_seen);
            let age = now_ms.saturating_sub(ref_ms);
            let mut st = entry.status.write();
            if age >= offline_after_ms {
                *st = GatewayStatus::Offline;
            } else if age >= stale_after_ms {
                *st = GatewayStatus::Stale;
            } else {
                *st = GatewayStatus::Online;
            }
        }
    }

    pub fn list_summaries(&self, now_ms: u64) -> Vec<ReaderSummaryView> {
        let mut out: Vec<ReaderSummaryView> = self
            .readers
            .iter()
            .map(|entry| {
                let last_hb = entry.last_hb_ms.load(Ordering::Relaxed);
                let last_seen = entry.last_seen_ms.load(Ordering::Relaxed);
                let last_hb_ago = if last_hb == 0 {
                    String::from("-")
                } else {
                    format_ago(now_ms.saturating_sub(last_hb) / 1000)
                };
                let accepted_60s = entry.accepted_60s.load(Ordering::Relaxed);
                let dropped_60s = entry.dropped_60s.load(Ordering::Relaxed);
                let total_60s = entry.total_60s.load(Ordering::Relaxed);
                let win_view =
                    Window60sStats::from_tuples([(total_60s, accepted_60s, dropped_60s)]);
                ReaderSummaryView {
                    reader_code: entry.reader_code.to_string(),
                    status: entry.status.read().as_str(),
                    last_hb_ago,
                    last_seen_ago: format_ago(now_ms.saturating_sub(last_seen) / 1000),
                    current_pps: entry.current_pps.load(Ordering::Relaxed),
                    peak_pps: entry.peak_pps.load(Ordering::Relaxed),
                    peak_pps_60s: entry.peak_pps_60s.load(Ordering::Relaxed),
                    accepted_packets: entry.accepted_packets.load(Ordering::Relaxed),
                    dropped_packets: entry.drops.window_60s_total(now_ms),
                    total_packets: entry.total_packets.load(Ordering::Relaxed),
                    accepted_60s,
                    dropped_60s,
                    accept_pct_label: win_view.acceptance_label(),
                    accept_pct_tone: win_view.acceptance_tone(),
                    active_beacons: entry.active_beacons.load(Ordering::Relaxed),
                }
            })
            .collect();
        out.sort_by(|a, b| a.reader_code.cmp(&b.reader_code));
        out
    }

    pub fn get_summary(&self, reader_code: &str, now_ms: u64) -> Option<ReaderSummaryView> {
        self.list_summaries(now_ms)
            .into_iter()
            .find(|r| r.reader_code == reader_code)
    }

    pub fn count_online(&self) -> usize {
        self.readers
            .iter()
            .filter(|e| *e.status.read() == GatewayStatus::Online)
            .count()
    }

    pub fn count_total(&self) -> usize {
        self.readers.len()
    }

    pub fn keys(&self) -> Vec<CompactString> {
        self.readers.iter().map(|e| e.key().clone()).collect()
    }

    pub fn monotonic_drop_total(&self, reader_code: &str) -> u64 {
        self.readers
            .get(reader_code)
            .map(|r| r.drops.monotonic_snapshot().iter().sum())
            .unwrap_or(0)
    }

    pub fn drop_snapshot(&self, reader_code: Option<&str>, now_ms: u64) -> [u64; 8] {
        match reader_code {
            Some(code) => self
                .readers
                .get(code)
                .map(|r| r.drops.window_60s_snapshot(now_ms))
                .unwrap_or([0; 8]),
            None => {
                let mut sum = [0u64; 8];
                for entry in self.readers.iter() {
                    let s = entry.drops.window_60s_snapshot(now_ms);
                    for (acc, v) in sum.iter_mut().zip(s.iter()) {
                        *acc = acc.saturating_add(*v);
                    }
                }
                sum
            }
        }
    }

    pub fn reset_counters(&self) {
        for entry in self.readers.iter() {
            entry.total_packets.store(0, Ordering::Relaxed);
            entry.accepted_packets.store(0, Ordering::Relaxed);
            entry.current_pps.store(0, Ordering::Relaxed);
            entry.peak_pps.store(0, Ordering::Relaxed);
            entry.peak_pps_60s.store(0, Ordering::Relaxed);
            entry.accepted_60s.store(0, Ordering::Relaxed);
            entry.dropped_60s.store(0, Ordering::Relaxed);
            entry.total_60s.store(0, Ordering::Relaxed);
            entry.active_beacons.store(0, Ordering::Relaxed);
            entry.drops.reset();
        }
    }
}
