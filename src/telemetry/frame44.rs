use crate::telemetry::types::{EpochSec, MacAddress, RssiDbm};
use serde::Serialize;
use thiserror::Error;

pub const FRAME_BYTES: usize = 44;
pub const MAX_AD_PAYLOAD_LEN: usize = 31;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum FrameDecodeError {
    #[error("payload length {0} is not a positive multiple of 44 bytes")]
    InvalidFrameBatchSize(usize),
    #[error("malformed advertising payload length {0} (> 31 bytes)")]
    MalformedAdLength(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MqttBleFrame44 {
    pub timestamp: EpochSec,
    pub mac: MacAddress,
    pub pdu_type: u8,
    pub rssi: RssiDbm,
    pub payload_len: u8,
    pub ad_payload: [u8; MAX_AD_PAYLOAD_LEN],
}

impl MqttBleFrame44 {
    pub fn parse_single(chunk: &[u8; FRAME_BYTES]) -> Result<Self, FrameDecodeError> {
        let payload_len = chunk[12];
        if usize::from(payload_len) > MAX_AD_PAYLOAD_LEN {
            return Err(FrameDecodeError::MalformedAdLength(payload_len));
        }

        let timestamp = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let mac = MacAddress([chunk[4], chunk[5], chunk[6], chunk[7], chunk[8], chunk[9]]);
        let pdu_type = chunk[10];
        let rssi = RssiDbm(chunk[11] as i8);
        let mut ad_payload = [0u8; MAX_AD_PAYLOAD_LEN];
        ad_payload.copy_from_slice(&chunk[13..44]);

        Ok(Self {
            timestamp: EpochSec(timestamp),
            mac,
            pdu_type,
            rssi,
            payload_len,
            ad_payload,
        })
    }

    pub fn active_ad_slice(&self) -> &[u8] {
        let len = usize::from(self.payload_len).min(MAX_AD_PAYLOAD_LEN);
        &self.ad_payload[..len]
    }

    pub fn to_bytes(&self) -> [u8; FRAME_BYTES] {
        let mut out = [0u8; FRAME_BYTES];
        out[0..4].copy_from_slice(&self.timestamp.0.to_be_bytes());
        out[4..10].copy_from_slice(&self.mac.0);
        out[10] = self.pdu_type;
        out[11] = self.rssi.0 as u8;
        out[12] = self.payload_len;
        out[13..44].copy_from_slice(&self.ad_payload);
        out
    }

    pub fn pdu_label(&self) -> compact_str::CompactString {
        match self.pdu_type {
            0 => compact_str::CompactString::const_new("ADV_IND"),
            1 => compact_str::CompactString::const_new("ADV_DIRECT_IND"),
            2 => compact_str::CompactString::const_new("ADV_NONCONN_IND"),
            3 => compact_str::CompactString::const_new("SCAN_REQ"),
            4 => compact_str::CompactString::const_new("SCAN_RSP"),
            5 => compact_str::CompactString::const_new("CONNECT_IND"),
            6 => compact_str::CompactString::const_new("ADV_SCAN_IND"),
            other => compact_str::format_compact!("0x{:02X}", other),
        }
    }

    pub fn breakdown(&self) -> Raw44Breakdown {
        let raw = self.to_bytes();
        Raw44Breakdown {
            timestamp_hex: fmt_spaced_hex(&raw[0..4]),
            mac_hex: fmt_spaced_hex(&raw[4..10]),
            pdu_hex: fmt_spaced_hex(&raw[10..11]),
            rssi_hex: fmt_spaced_hex(&raw[11..12]),
            len_hex: fmt_spaced_hex(&raw[12..13]),
            ad_hex: fmt_spaced_hex(&raw[13..44]),
            full_hex: fmt_spaced_hex(&raw),
            pdu_label: self.pdu_label().to_string(),
            rssi_dbm: self.rssi.0,
            payload_len: self.payload_len,
        }
    }
}

pub fn iter_frame_chunks(
    payload: &[u8],
) -> Result<impl Iterator<Item = &[u8; FRAME_BYTES]>, FrameDecodeError> {
    if payload.len() < FRAME_BYTES || !payload.len().is_multiple_of(FRAME_BYTES) {
        return Err(FrameDecodeError::InvalidFrameBatchSize(payload.len()));
    }
    Ok(payload.as_chunks::<FRAME_BYTES>().0.iter())
}

#[derive(Clone, Debug, Serialize)]
pub struct Raw44Breakdown {
    pub timestamp_hex: String,
    pub mac_hex: String,
    pub pdu_hex: String,
    pub rssi_hex: String,
    pub len_hex: String,
    pub ad_hex: String,
    pub full_hex: String,
    pub pdu_label: String,
    pub rssi_dbm: i8,
    pub payload_len: u8,
}

fn fmt_spaced_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 3);
    for (idx, b) in bytes.iter().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        use std::fmt::Write;
        let _ = write!(out, "{b:02X}");
    }
    out
}
