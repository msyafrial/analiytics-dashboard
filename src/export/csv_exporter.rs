use crate::security::csv_sanitizer::{
    sanitize_formula_text, sanitize_formula_text_allowing_signed_number,
};
use crate::telemetry::gateway_fleet::current_epoch_ms;
use crate::telemetry::reader::registry::{
    ReaderBeaconRegistry, ReaderUniqueEntry, entry_rate_ppm as reader_entry_rate_ppm,
};
use crate::telemetry::registry::{BeaconRegistry, UniqueBeaconEntry, entry_rate_ppm};
use crate::telemetry::types::GatewayKey;
use bytes::Bytes;
use futures_util::stream;
use std::convert::Infallible;
use std::sync::Arc;

pub fn stream_beacons_csv(
    registry: Arc<BeaconRegistry>,
    scope: Option<GatewayKey>,
) -> impl futures_util::Stream<Item = Result<Bytes, Infallible>> + Send + 'static {
    let now_ms = current_epoch_ms();
    let snapshot = registry.export_snapshot(scope.as_ref());
    let header = Bytes::from_static(
        b"timestamp_iso,topic_prefix,strongest_gateway_id,gateway_count,mac,protocol,rssi_dbm,rate_ppm_60s,uuid_or_namespace,major,minor,summary,raw_44b_hex\n",
    );

    let chunks = std::iter::once(Ok(header)).chain(snapshot.into_iter().map(move |entry| {
        let line = format_csv_row(&entry, scope.as_ref(), now_ms);
        Ok(Bytes::from(line))
    }));

    stream::iter(chunks)
}

fn format_csv_row(entry: &UniqueBeaconEntry, scope: Option<&GatewayKey>, now_ms: u64) -> Vec<u8> {
    let mut wtr = csv::WriterBuilder::new()
        .has_headers(false)
        .from_writer(Vec::with_capacity(256));

    let ts_iso = chrono::DateTime::from_timestamp((entry.last_seen_ms / 1000) as i64, 0)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_else(|| String::from("-"));

    let rate_ppm = entry_rate_ppm(entry, scope, now_ms);
    let (prefix, gw_id, rssi) = match scope {
        Some(k) => {
            if let Some(s) = entry.by_gateway.get(k) {
                (k.prefix.as_str(), k.device_id.as_str(), s.last_rssi)
            } else {
                (
                    entry.strongest_gateway.prefix.as_str(),
                    entry.strongest_gateway.device_id.as_str(),
                    entry.best_active_rssi,
                )
            }
        }
        None => (
            entry.strongest_gateway.prefix.as_str(),
            entry.strongest_gateway.device_id.as_str(),
            entry.best_active_rssi,
        ),
    };

    let primary_slot = entry.slots.last();
    let uuid = primary_slot
        .and_then(|s| s.decoded.uuid.as_deref())
        .unwrap_or("-");
    let major = primary_slot
        .and_then(|s| s.decoded.major)
        .map(|v| v.to_string())
        .unwrap_or_else(|| String::from("-"));
    let minor = primary_slot
        .and_then(|s| s.decoded.minor)
        .map(|v| v.to_string())
        .unwrap_or_else(|| String::from("-"));
    let summary = primary_slot
        .map(|s| s.decoded.summary.as_str())
        .unwrap_or("-");
    let raw_hex = primary_slot
        .map(|s| s.frame.breakdown().full_hex)
        .unwrap_or_else(|| String::from("-"));

    let _ = wtr.write_record([
        sanitize_formula_text(&ts_iso),
        sanitize_formula_text(prefix),
        sanitize_formula_text(gw_id),
        entry.by_gateway.len().to_string(),
        sanitize_formula_text(&entry.mac.to_string()),
        sanitize_formula_text(entry.primary_protocol.label()),
        sanitize_formula_text_allowing_signed_number(&rssi.to_string()),
        rate_ppm.to_string(),
        sanitize_formula_text(uuid),
        sanitize_formula_text(&major),
        sanitize_formula_text(&minor),
        sanitize_formula_text(summary),
        sanitize_formula_text(&raw_hex),
    ]);

    wtr.into_inner().unwrap_or_default()
}

pub fn stream_reader_beacons_csv(
    registry: Arc<ReaderBeaconRegistry>,
    scope: Option<String>,
) -> impl futures_util::Stream<Item = Result<Bytes, Infallible>> + Send + 'static {
    let now_ms = current_epoch_ms();
    let snapshot = registry.export_snapshot(scope.as_deref());
    let header = Bytes::from_static(
        b"timestamp_iso,reader_code,reader_count,major,minor,rssi_dbm,rate_ppm_60s\n",
    );

    let chunks = std::iter::once(Ok(header)).chain(snapshot.into_iter().map(move |entry| {
        let line = format_reader_csv_row(&entry, scope.as_deref(), now_ms);
        Ok(Bytes::from(line))
    }));

    stream::iter(chunks)
}

fn format_reader_csv_row(entry: &ReaderUniqueEntry, scope: Option<&str>, now_ms: u64) -> Vec<u8> {
    let mut wtr = csv::WriterBuilder::new()
        .has_headers(false)
        .from_writer(Vec::with_capacity(128));

    let ts_iso = chrono::DateTime::from_timestamp((entry.last_seen_ms / 1000) as i64, 0)
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_else(|| String::from("-"));

    let rate_ppm = reader_entry_rate_ppm(entry, scope, now_ms);
    let (reader_code, rssi) = match scope {
        Some(code) => {
            if let Some(s) = entry.by_reader.get(code) {
                (code, s.last_rssi)
            } else {
                (entry.strongest_reader.as_str(), entry.best_active_rssi)
            }
        }
        None => (entry.strongest_reader.as_str(), entry.best_active_rssi),
    };

    let _ = wtr.write_record([
        sanitize_formula_text(&ts_iso),
        sanitize_formula_text(reader_code),
        entry.by_reader.len().to_string(),
        entry.key.major.to_string(),
        entry.key.minor.to_string(),
        sanitize_formula_text_allowing_signed_number(&rssi.to_string()),
        rate_ppm.to_string(),
    ]);

    wtr.into_inner().unwrap_or_default()
}
