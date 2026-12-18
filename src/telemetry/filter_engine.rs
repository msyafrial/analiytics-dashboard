use crate::telemetry::ble_decoder::DecodedBeacon;
use crate::telemetry::frame44::MqttBleFrame44;
use crate::telemetry::types::{DropReason, MacAddress, ProtocolKind};
use compact_str::CompactString;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActiveFilterRules {
    pub rssi_min: i8,
    pub uuid: String,
    pub majors: Vec<u16>,
    pub reject_unknown: bool,
    pub max_drift_sec: u32,
}

impl Default for ActiveFilterRules {
    fn default() -> Self {
        Self {
            rssi_min: -100,
            uuid: String::new(),
            majors: Vec::new(),
            reject_unknown: false,
            max_drift_sec: 300,
        }
    }
}

impl ActiveFilterRules {
    pub fn evaluate(
        &self,
        frame: &MqttBleFrame44,
        decoded: &DecodedBeacon,
        now_epoch: u64,
    ) -> Result<(), DropReason> {
        if self.max_drift_sec > 0 {
            let pkt_ts = u64::from(frame.timestamp.0);
            let drift = now_epoch.abs_diff(pkt_ts);
            if drift > u64::from(self.max_drift_sec) {
                return Err(DropReason::TtlDrift);
            }
        }

        if frame.rssi.0 < self.rssi_min {
            return Err(DropReason::RssiThreshold);
        }

        if !self.uuid.trim().is_empty() {
            let needle = self.uuid.trim();
            let matches = decoded
                .uuid
                .as_deref()
                .is_some_and(|u| u.eq_ignore_ascii_case(needle));
            if !matches {
                return Err(DropReason::UuidMismatch);
            }
        }

        if !self.majors.is_empty() {
            let matches = decoded.major.is_some_and(|m| self.majors.contains(&m));
            if !matches {
                return Err(DropReason::MajorMinorMismatch);
            }
        }

        if self.reject_unknown && decoded.protocol == ProtocolKind::Raw {
            return Err(DropReason::UnknownProtocol);
        }

        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct AtomicDropCounters {
    counts: [AtomicU64; 8],
}

impl AtomicDropCounters {
    pub fn increment(&self, reason: DropReason) {
        self.counts[reason.code() as usize].fetch_add(1, Ordering::Relaxed);
    }

    pub fn increment_by(&self, reason: DropReason, n: u64) {
        self.counts[reason.code() as usize].fetch_add(n, Ordering::Relaxed);
    }

    pub fn get(&self, reason: DropReason) -> u64 {
        self.counts[reason.code() as usize].load(Ordering::Relaxed)
    }

    pub fn snapshot(&self) -> [u64; 8] {
        [
            self.counts[0].load(Ordering::Relaxed),
            self.counts[1].load(Ordering::Relaxed),
            self.counts[2].load(Ordering::Relaxed),
            self.counts[3].load(Ordering::Relaxed),
            self.counts[4].load(Ordering::Relaxed),
            self.counts[5].load(Ordering::Relaxed),
            self.counts[6].load(Ordering::Relaxed),
            self.counts[7].load(Ordering::Relaxed),
        ]
    }

    pub fn total(&self) -> u64 {
        self.snapshot().iter().sum()
    }

    pub fn reset(&self) {
        for c in &self.counts {
            c.store(0, Ordering::Relaxed);
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct DroppedFrameItem {
    pub seq: u64,
    pub time_label: String,
    pub timestamp_sec: u32,
    pub gateway_key: CompactString,
    pub mac: String,
    pub rssi: i8,
    pub reason: DropReason,
    pub reason_label: &'static str,
    pub detail: CompactString,
}

impl DroppedFrameItem {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        seq: u64,
        time_label: String,
        timestamp_sec: u32,
        gateway_key: CompactString,
        mac: MacAddress,
        rssi: i8,
        reason: DropReason,
        detail: CompactString,
    ) -> Self {
        Self {
            seq,
            time_label,
            timestamp_sec,
            gateway_key,
            mac: mac.to_string(),
            rssi,
            reason,
            reason_label: reason.label(),
            detail,
        }
    }
}

pub fn current_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
