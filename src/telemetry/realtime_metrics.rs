use crate::telemetry::types::DropReason;
use parking_lot::Mutex;
use serde::Serialize;

const DROP_WINDOW_SECS: usize = 60;
const RATE_BUCKET_MS: u64 = 30_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RollingRate {
    curr_cnt: u16,
    prev_cnt: u16,
    bucket_id: u32,
}

impl RollingRate {
    pub fn record(&mut self, now_ms: u64) {
        let bucket = (now_ms / RATE_BUCKET_MS) as u32;
        if bucket == self.bucket_id {
            self.curr_cnt = self.curr_cnt.saturating_add(1);
        } else if bucket == self.bucket_id.saturating_add(1) {
            self.prev_cnt = self.curr_cnt;
            self.curr_cnt = 1;
            self.bucket_id = bucket;
        } else {
            self.prev_cnt = 0;
            self.curr_cnt = 1;
            self.bucket_id = bucket;
        }
    }

    pub fn rate_ppm(&self, now_ms: u64) -> u32 {
        if self.curr_cnt == 0 && self.prev_cnt == 0 {
            return 0;
        }
        let bucket = (now_ms / RATE_BUCKET_MS) as u32;
        let elapsed = (now_ms % RATE_BUCKET_MS) as f32 / (RATE_BUCKET_MS as f32);
        let rolling_30s = if bucket == self.bucket_id {
            f32::from(self.curr_cnt) + f32::from(self.prev_cnt) * (1.0 - elapsed)
        } else if bucket == self.bucket_id.saturating_add(1) {
            f32::from(self.curr_cnt) * (1.0 - elapsed)
        } else {
            0.0
        };
        (rolling_30s * 2.0).round().max(0.0) as u32
    }
}

pub fn format_rate_ppm(ppm: u32) -> String {
    format!("{ppm} /min")
}

#[derive(Debug)]
struct DropWindowInner {
    monotonic: [u64; 8],
    slots: [[u32; 8]; DROP_WINDOW_SECS],
    last_sec: u64,
    initialized: bool,
}

impl Default for DropWindowInner {
    fn default() -> Self {
        Self {
            monotonic: [0; 8],
            slots: [[0; 8]; DROP_WINDOW_SECS],
            last_sec: 0,
            initialized: false,
        }
    }
}

impl DropWindowInner {
    fn advance_to(&mut self, sec: u64) {
        if !self.initialized {
            self.last_sec = sec;
            self.initialized = true;
            return;
        }
        if sec <= self.last_sec {
            return;
        }
        let delta = sec - self.last_sec;
        if delta >= DROP_WINDOW_SECS as u64 {
            self.slots = [[0; 8]; DROP_WINDOW_SECS];
        } else {
            for offset in 1..=delta {
                let idx = ((self.last_sec + offset) % DROP_WINDOW_SECS as u64) as usize;
                self.slots[idx] = [0; 8];
            }
        }
        self.last_sec = sec;
    }
}

#[derive(Debug, Default)]
pub struct SlidingDropWindow {
    inner: Mutex<DropWindowInner>,
}

impl SlidingDropWindow {
    pub fn record(&self, reason: DropReason, count: u64, now_ms: u64) {
        let idx = reason.code() as usize;
        let sec = now_ms / 1000;
        let count_u32 = count.min(u64::from(u32::MAX)) as u32;
        let mut guard = self.inner.lock();
        guard.monotonic[idx] = guard.monotonic[idx].saturating_add(count);
        guard.advance_to(sec);
        let slot_idx = (sec % DROP_WINDOW_SECS as u64) as usize;
        guard.slots[slot_idx][idx] = guard.slots[slot_idx][idx].saturating_add(count_u32);
    }

    pub fn monotonic_snapshot(&self) -> [u64; 8] {
        self.inner.lock().monotonic
    }

    pub fn window_60s_snapshot(&self, now_ms: u64) -> [u64; 8] {
        let mut guard = self.inner.lock();
        if !guard.initialized {
            return [0; 8];
        }
        guard.advance_to(now_ms / 1000);
        let mut sum = [0u64; 8];
        for slot in &guard.slots {
            for (acc, v) in sum.iter_mut().zip(slot.iter()) {
                *acc = acc.saturating_add(u64::from(*v));
            }
        }
        sum
    }

    pub fn window_60s_total(&self, now_ms: u64) -> u64 {
        self.window_60s_snapshot(now_ms).iter().sum()
    }

    pub fn reset(&self) {
        *self.inner.lock() = DropWindowInner::default();
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Window60sStats {
    pub total_60s: u64,
    pub accepted_60s: u64,
    pub dropped_60s: u64,
    pub avg_pps_60s: u64,
    pub peak_pps_60s: u64,
    pub accept_rate_tenths: u16,
}

impl Window60sStats {
    pub fn from_tuples<I>(iter: I) -> Self
    where
        I: IntoIterator<Item = (u64, u64, u64)>,
    {
        let mut total_60s = 0u64;
        let mut accepted_60s = 0u64;
        let mut dropped_60s = 0u64;
        let mut peak_pps_60s = 0u64;
        let mut samples = 0u64;

        for (total, acc, drp) in iter {
            total_60s = total_60s.saturating_add(total);
            accepted_60s = accepted_60s.saturating_add(acc);
            dropped_60s = dropped_60s.saturating_add(drp);
            peak_pps_60s = peak_pps_60s.max(total);
            samples += 1;
        }

        let avg_pps_60s = total_60s.checked_div(samples).unwrap_or(0);
        let accept_rate_tenths = accepted_60s
            .saturating_mul(1000)
            .saturating_add(total_60s / 2)
            .checked_div(total_60s)
            .map_or(1000, |v| {
                let rounded = v.min(1000) as u16;
                if accepted_60s < total_60s {
                    rounded.min(999)
                } else {
                    rounded
                }
            });

        Self {
            total_60s,
            accepted_60s,
            dropped_60s,
            avg_pps_60s,
            peak_pps_60s,
            accept_rate_tenths,
        }
    }

    pub fn acceptance_label(&self) -> String {
        if self.total_60s == 0 {
            String::from("--")
        } else {
            format!("{:.1}%", f64::from(self.accept_rate_tenths) / 10.0)
        }
    }

    pub fn acceptance_tone(&self) -> &'static str {
        if self.total_60s == 0 {
            ""
        } else if self.accept_rate_tenths >= 980 {
            "tone-good"
        } else if self.accept_rate_tenths >= 900 {
            "tone-warn"
        } else {
            "tone-bad"
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct SignalBandsView {
    pub near_count: usize,
    pub near_pct: u8,
    pub good_count: usize,
    pub good_pct: u8,
    pub fair_count: usize,
    pub fair_pct: u8,
    pub weak_count: usize,
    pub weak_pct: u8,
    pub total: usize,
}

#[derive(Default)]
pub struct SignalBandsBuilder {
    near_count: usize,
    good_count: usize,
    fair_count: usize,
    weak_count: usize,
}

impl SignalBandsBuilder {
    pub fn push(&mut self, rssi: i8) {
        if rssi >= -60 {
            self.near_count += 1;
        } else if rssi >= -72 {
            self.good_count += 1;
        } else if rssi >= -84 {
            self.fair_count += 1;
        } else {
            self.weak_count += 1;
        }
    }

    pub fn finish(self) -> SignalBandsView {
        let total = self.near_count + self.good_count + self.fair_count + self.weak_count;
        SignalBandsView {
            near_count: self.near_count,
            near_pct: pct_u8(self.near_count, total),
            good_count: self.good_count,
            good_pct: pct_u8(self.good_count, total),
            fair_count: self.fair_count,
            fair_pct: pct_u8(self.fair_count, total),
            weak_count: self.weak_count,
            weak_pct: pct_u8(self.weak_count, total),
            total,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct MixItemView {
    pub label: String,
    pub bar_class: &'static str,
    pub count: usize,
    pub pct: u8,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct CoverageStatsView {
    pub single_count: usize,
    pub single_pct: u8,
    pub multi_count: usize,
    pub multi_pct: u8,
    pub active_5s: usize,
}

impl CoverageStatsView {
    pub fn from_counts(single_count: usize, multi_count: usize, active_5s: usize) -> Self {
        let total = single_count + multi_count;
        Self {
            single_count,
            single_pct: pct_u8(single_count, total),
            multi_count,
            multi_pct: pct_u8(multi_count, total),
            active_5s,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct NodeLoadItemView {
    pub name: String,
    pub pps: u64,
    pub pct: u8,
    pub beacons: u64,
    pub status: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct AnalyticsStripView {
    pub bands: SignalBandsView,
    pub mix_title: &'static str,
    pub mix_empty: &'static str,
    pub mix_items: Vec<MixItemView>,
    pub fleet_title: &'static str,
    pub fleet_empty: &'static str,
    pub coverage: CoverageStatsView,
    pub top_nodes: Vec<NodeLoadItemView>,
}

pub fn pct_u8(part: usize, total: usize) -> u8 {
    part.saturating_mul(100)
        .saturating_add(total / 2)
        .checked_div(total)
        .map_or(0, |v| v.min(100) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolling_rate_interpolates_and_decays_to_zero() {
        let mut r = RollingRate::default();
        for i in 0..15 {
            r.record(60_000 + i * 2_000);
        }
        assert_eq!(r.rate_ppm(89_999), 30);
        assert_eq!(r.rate_ppm(90_000), 30);
        assert_eq!(r.rate_ppm(105_000), 15);
        assert_eq!(r.rate_ppm(120_000), 0);
    }

    #[test]
    fn sliding_drop_window_clears_expired_slots_after_60s() {
        let w = SlidingDropWindow::default();
        w.record(DropReason::RssiThreshold, 4, 10_000);
        w.record(DropReason::MalformedFrame, 2, 40_000);
        assert_eq!(w.window_60s_total(45_000), 6);
        assert_eq!(w.window_60s_total(70_000), 2);
        assert_eq!(w.window_60s_total(100_000), 0);
        assert_eq!(
            w.monotonic_snapshot()[DropReason::RssiThreshold.code() as usize],
            4
        );
    }

    #[test]
    fn signal_bands_and_window_stats_compute_cleanly() {
        let mut b = SignalBandsBuilder::default();
        b.push(-55);
        b.push(-65);
        b.push(-78);
        b.push(-90);
        let bands = b.finish();
        assert_eq!(bands.total, 4);
        assert_eq!(bands.near_pct, 25);
        assert_eq!(bands.good_pct, 25);
        assert_eq!(bands.fair_pct, 25);
        assert_eq!(bands.weak_pct, 25);

        let stats = Window60sStats::from_tuples([(100, 95, 5), (50, 50, 0)]);
        assert_eq!(stats.total_60s, 150);
        assert_eq!(stats.accepted_60s, 145);
        assert_eq!(stats.dropped_60s, 5);
        assert_eq!(stats.peak_pps_60s, 100);
        assert_eq!(stats.avg_pps_60s, 75);
        assert_eq!(stats.acceptance_label(), "96.7%");
        assert_eq!(stats.acceptance_tone(), "tone-warn");
    }
}
