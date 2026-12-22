use crate::security::csv_sanitizer::sanitize_formula_text;
use crate::telemetry::gateway_fleet::{GatewayFleet, current_epoch_ms};
use crate::telemetry::reader::fleet::ReaderFleet;
use crate::telemetry::reader::registry::{
    ReaderBeaconKey, ReaderBeaconRegistry, entry_rate_ppm as reader_entry_rate_ppm,
};
use crate::telemetry::registry::{BeaconRegistry, RawRssiSample, entry_rate_ppm, format_local_ms};
use crate::telemetry::types::{GatewayKey, MacAddress};
use rust_xlsxwriter::{Format, Workbook};
use std::collections::BTreeMap;

pub fn build_telemetry_workbook(
    fleet: &GatewayFleet,
    registry: &BeaconRegistry,
    scope: &[GatewayKey],
    target_mac: Option<MacAddress>,
    window_sec: u8,
) -> Result<Vec<u8>, String> {
    let mut wb = Workbook::new();
    let header_fmt = Format::new().set_bold();

    write_beacons_sheet(&mut wb, &header_fmt, registry, scope)?;
    write_gateways_sheet(&mut wb, &header_fmt, fleet)?;
    if let Some(mac) = target_mac {
        write_rssi_sheet(&mut wb, &header_fmt, registry, mac, window_sec, scope)?;
    }

    wb.save_to_buffer().map_err(|e| e.to_string())
}

pub fn build_reader_workbook(
    fleet: &ReaderFleet,
    registry: &ReaderBeaconRegistry,
    scope: Option<&str>,
    target_key: Option<ReaderBeaconKey>,
    window_sec: u8,
) -> Result<Vec<u8>, String> {
    let mut wb = Workbook::new();
    let header_fmt = Format::new().set_bold();

    write_reader_beacons_sheet(&mut wb, &header_fmt, registry, scope)?;
    write_readers_sheet(&mut wb, &header_fmt, fleet)?;
    if let Some(key) = target_key {
        write_reader_rssi_sheet(&mut wb, &header_fmt, registry, key, window_sec, scope)?;
    }

    wb.save_to_buffer().map_err(|e| e.to_string())
}

pub fn build_rssi_only_workbook(
    registry: &BeaconRegistry,
    scope: &[GatewayKey],
    target_mac: Option<MacAddress>,
    window_sec: u8,
) -> Result<Vec<u8>, String> {
    let resolved_mac = target_mac.or_else(|| registry.first_mac_in_scope(scope));
    let beacon_id = resolved_mac
        .map(|m| m.to_string())
        .unwrap_or_else(|| String::from("-"));
    let samples = resolved_mac
        .map(|mac| registry.snapshot_raw_rssi(mac, window_sec, scope, current_epoch_ms()))
        .unwrap_or_default();
    let scope_label = if scope.is_empty() {
        String::from("all")
    } else {
        scope
            .iter()
            .map(|k| k.composite())
            .collect::<Vec<_>>()
            .join(", ")
    };
    build_raw_rssi_workbook(
        &samples,
        &beacon_id,
        window_sec,
        "Gateway ID",
        "MAC Address",
        &scope_label,
    )
}

pub fn build_reader_rssi_only_workbook(
    registry: &ReaderBeaconRegistry,
    scope: Option<&str>,
    target_key: Option<ReaderBeaconKey>,
    window_sec: u8,
    overlay_all: bool,
) -> Result<Vec<u8>, String> {
    let resolved_key = target_key.or_else(|| registry.first_key_in_scope(scope));
    let beacon_id = resolved_key
        .map(|k| k.to_string())
        .unwrap_or_else(|| String::from("-"));
    let samples = resolved_key
        .map(|key| {
            registry.snapshot_raw_rssi(key, window_sec, scope, overlay_all, current_epoch_ms())
        })
        .unwrap_or_default();
    let scope_label = scope.unwrap_or("all");
    build_raw_rssi_workbook(
        &samples,
        &beacon_id,
        window_sec,
        "Reader ID",
        "Major:Minor",
        scope_label,
    )
}

fn build_raw_rssi_workbook(
    samples: &[RawRssiSample],
    beacon_id: &str,
    window_sec: u8,
    node_label: &str,
    beacon_label: &str,
    scope_label: &str,
) -> Result<Vec<u8>, String> {
    let mut wb = Workbook::new();
    let header_fmt = Format::new().set_bold();

    let ws_data = wb.add_worksheet();
    let _ = ws_data.set_name("RSSI Chart Data");
    let data_headers = ["Timestamp (Local)", node_label, beacon_label, "RSSI (dBm)"];
    for (col, title) in data_headers.iter().enumerate() {
        let _ = ws_data.write_string_with_format(0, col as u16, *title, &header_fmt);
    }

    if samples.is_empty() {
        let _ = ws_data.write_string(1, 0, "No active RSSI samples for selected scope");
    } else {
        for (idx, sample) in samples.iter().enumerate() {
            let r = (idx + 1) as u32;
            let _ =
                ws_data.write_string(r, 0, sanitize_formula_text(&format_local_ms(sample.ts_ms)));
            let _ = ws_data.write_string(r, 1, sanitize_formula_text(sample.node_id.as_str()));
            let _ = ws_data.write_string(r, 2, sanitize_formula_text(beacon_id));
            let _ = ws_data.write_number(r, 3, f64::from(sample.rssi));
        }
    }

    let ws_sum = wb.add_worksheet();
    let _ = ws_sum.set_name("RSSI Summary");
    let sum_headers = [
        node_label,
        beacon_label,
        "Window (s)",
        "Scope",
        "Last RSSI (dBm)",
        "Avg RSSI (dBm)",
        "Min RSSI (dBm)",
        "Max RSSI (dBm)",
        "Samples",
    ];
    for (col, title) in sum_headers.iter().enumerate() {
        let _ = ws_sum.write_string_with_format(0, col as u16, *title, &header_fmt);
    }

    if samples.is_empty() {
        let _ = ws_sum.write_string(1, 0, "No active RSSI samples for selected scope");
    } else {
        let mut by_node: BTreeMap<&str, (u64, i64, i8, i8, i8)> = BTreeMap::new();
        let mut all_cnt = 0u64;
        let mut all_sum = 0i64;
        let mut all_min = i8::MAX;
        let mut all_max = i8::MIN;
        let mut all_last = 0i8;

        for s in samples {
            all_cnt += 1;
            all_sum += i64::from(s.rssi);
            all_min = all_min.min(s.rssi);
            all_max = all_max.max(s.rssi);
            all_last = s.rssi;

            let entry = by_node
                .entry(s.node_id.as_str())
                .or_insert((0, 0, s.rssi, s.rssi, s.rssi));
            entry.0 += 1;
            entry.1 += i64::from(s.rssi);
            entry.2 = entry.2.min(s.rssi);
            entry.3 = entry.3.max(s.rssi);
            entry.4 = s.rssi;
        }

        let mut r = 1u32;
        for (node, (cnt, sum, min_v, max_v, last_v)) in &by_node {
            let avg = (*sum as f64 / *cnt as f64).round();
            let _ = ws_sum.write_string(r, 0, sanitize_formula_text(node));
            let _ = ws_sum.write_string(r, 1, sanitize_formula_text(beacon_id));
            let _ = ws_sum.write_number(r, 2, f64::from(window_sec));
            let _ = ws_sum.write_string(r, 3, sanitize_formula_text(scope_label));
            let _ = ws_sum.write_number(r, 4, f64::from(*last_v));
            let _ = ws_sum.write_number(r, 5, avg);
            let _ = ws_sum.write_number(r, 6, f64::from(*min_v));
            let _ = ws_sum.write_number(r, 7, f64::from(*max_v));
            let _ = ws_sum.write_number(r, 8, *cnt as f64);
            r += 1;
        }

        let overall_avg = (all_sum as f64 / all_cnt as f64).round();
        let _ = ws_sum.write_string_with_format(r, 0, "Overall", &header_fmt);
        let _ = ws_sum.write_string(r, 1, sanitize_formula_text(beacon_id));
        let _ = ws_sum.write_number(r, 2, f64::from(window_sec));
        let _ = ws_sum.write_string(r, 3, sanitize_formula_text(scope_label));
        let _ = ws_sum.write_number(r, 4, f64::from(all_last));
        let _ = ws_sum.write_number(r, 5, overall_avg);
        let _ = ws_sum.write_number(r, 6, f64::from(all_min));
        let _ = ws_sum.write_number(r, 7, f64::from(all_max));
        let _ = ws_sum.write_number(r, 8, all_cnt as f64);
    }

    wb.save_to_buffer().map_err(|e| e.to_string())
}

fn write_reader_beacons_sheet(
    wb: &mut Workbook,
    header_fmt: &Format,
    registry: &ReaderBeaconRegistry,
    scope: Option<&str>,
) -> Result<(), String> {
    let ws = wb.add_worksheet();
    let _ = ws.set_name("Unique iBeacons");
    let headers = [
        "Timestamp ISO",
        "Reader Code",
        "Readers",
        "Major",
        "Minor",
        "RSSI (dBm)",
        "Rate (pkt/min)",
    ];
    for (col, title) in headers.iter().enumerate() {
        let _ = ws.write_string_with_format(0, col as u16, *title, header_fmt);
    }

    let now_ms = current_epoch_ms();
    let entries = registry.export_snapshot(scope);
    for (row_idx, entry) in entries.iter().enumerate() {
        let r = (row_idx + 1) as u32;
        let ts_iso = chrono::DateTime::from_timestamp((entry.last_seen_ms / 1000) as i64, 0)
            .map(|dt| dt.to_rfc3339())
            .unwrap_or_else(|| String::from("-"));
        let _ = ws.write_string(r, 0, sanitize_formula_text(&ts_iso));
        let _ = ws.write_string(r, 1, sanitize_formula_text(entry.strongest_reader.as_str()));
        let _ = ws.write_number(r, 2, entry.by_reader.len() as f64);
        let _ = ws.write_number(r, 3, f64::from(entry.key.major));
        let _ = ws.write_number(r, 4, f64::from(entry.key.minor));
        let _ = ws.write_number(r, 5, f64::from(entry.best_active_rssi));
        let _ = ws.write_number(r, 6, f64::from(reader_entry_rate_ppm(entry, scope, now_ms)));
    }
    Ok(())
}

fn write_readers_sheet(
    wb: &mut Workbook,
    header_fmt: &Format,
    fleet: &ReaderFleet,
) -> Result<(), String> {
    let ws = wb.add_worksheet();
    let _ = ws.set_name("Readers");
    let headers = [
        "Reader Code",
        "Status",
        "Last HB",
        "Last Seen",
        "Rate (pkt/s)",
        "Peak (60s)",
        "Accept (60s)",
        "Dropped (60s)",
        "Accept %",
        "iBeacons",
    ];
    for (col, title) in headers.iter().enumerate() {
        let _ = ws.write_string_with_format(0, col as u16, *title, header_fmt);
    }

    let list = fleet.list_summaries(current_epoch_ms());
    for (idx, rdr) in list.iter().enumerate() {
        let r = (idx + 1) as u32;
        let _ = ws.write_string(r, 0, sanitize_formula_text(&rdr.reader_code));
        let _ = ws.write_string(r, 1, sanitize_formula_text(rdr.status));
        let _ = ws.write_string(r, 2, sanitize_formula_text(&rdr.last_hb_ago));
        let _ = ws.write_string(r, 3, sanitize_formula_text(&rdr.last_seen_ago));
        let _ = ws.write_number(r, 4, rdr.current_pps as f64);
        let _ = ws.write_number(r, 5, rdr.peak_pps_60s as f64);
        let _ = ws.write_number(r, 6, rdr.accepted_60s as f64);
        let _ = ws.write_number(r, 7, rdr.dropped_60s as f64);
        let _ = ws.write_string(r, 8, sanitize_formula_text(&rdr.accept_pct_label));
        let _ = ws.write_number(r, 9, rdr.active_beacons as f64);
    }
    Ok(())
}

fn write_reader_rssi_sheet(
    wb: &mut Workbook,
    header_fmt: &Format,
    registry: &ReaderBeaconRegistry,
    key: ReaderBeaconKey,
    window_sec: u8,
    scope: Option<&str>,
) -> Result<(), String> {
    let series = registry.build_rssi_series(key, window_sec, scope, true);
    let ws = wb.add_worksheet();
    let _ = ws.set_name("RSSI Telemetry");
    let headers = ["iBeacon", "Reader Code", "Timestamp ISO", "RSSI (dBm)"];
    for (col, title) in headers.iter().enumerate() {
        let _ = ws.write_string_with_format(0, col as u16, *title, header_fmt);
    }
    let mut r = 1u32;
    for curve in &series.curves {
        for pt in &curve.points {
            let Some(rssi_val) = pt.rssi else {
                continue;
            };
            let ts_iso = chrono::DateTime::from_timestamp((pt.ts_ms / 1000) as i64, 0)
                .map(|dt| dt.to_rfc3339())
                .unwrap_or_else(|| String::from("-"));
            let _ = ws.write_string(r, 0, sanitize_formula_text(&series.mac));
            let _ = ws.write_string(r, 1, sanitize_formula_text(&curve.gateway_key));
            let _ = ws.write_string(r, 2, sanitize_formula_text(&ts_iso));
            let _ = ws.write_number(r, 3, f64::from(rssi_val));
            r += 1;
        }
    }
    Ok(())
}

fn write_beacons_sheet(
    wb: &mut Workbook,
    header_fmt: &Format,
    registry: &BeaconRegistry,
    scope: &[GatewayKey],
) -> Result<(), String> {
    let ws = wb.add_worksheet();
    let _ = ws.set_name("Unique Beacons");
    let headers = [
        "Timestamp ISO",
        "Prefix",
        "Gateway ID",
        "Scanners",
        "MAC Address",
        "Protocol",
        "RSSI (dBm)",
        "Rate (pkt/min)",
        "UUID / Namespace",
        "Major",
        "Minor",
        "Summary",
    ];
    for (col, title) in headers.iter().enumerate() {
        let _ = ws.write_string_with_format(0, col as u16, *title, header_fmt);
    }

    let now_ms = current_epoch_ms();
    let entries = registry.export_snapshot(scope);
    for (row_idx, entry) in entries.iter().enumerate() {
        let r = (row_idx + 1) as u32;
        let ts_iso = chrono::DateTime::from_timestamp((entry.last_seen_ms / 1000) as i64, 0)
            .map(|dt| dt.to_rfc3339())
            .unwrap_or_else(|| String::from("-"));
        let slot = entry.slots.last();
        let _ = ws.write_string(r, 0, sanitize_formula_text(&ts_iso));
        let _ = ws.write_string(
            r,
            1,
            sanitize_formula_text(entry.strongest_gateway.prefix.as_str()),
        );
        let _ = ws.write_string(
            r,
            2,
            sanitize_formula_text(entry.strongest_gateway.device_id.as_str()),
        );
        let _ = ws.write_number(r, 3, entry.by_gateway.len() as f64);
        let _ = ws.write_string(r, 4, sanitize_formula_text(&entry.mac.to_string()));
        let _ = ws.write_string(r, 5, sanitize_formula_text(entry.primary_protocol.label()));
        let _ = ws.write_number(r, 6, f64::from(entry.best_active_rssi));
        let _ = ws.write_number(r, 7, f64::from(entry_rate_ppm(entry, scope, now_ms)));
        let _ = ws.write_string(
            r,
            8,
            sanitize_formula_text(slot.and_then(|s| s.decoded.uuid.as_deref()).unwrap_or("-")),
        );
        let _ = ws.write_string(
            r,
            9,
            slot.and_then(|s| s.decoded.major)
                .map(|m| m.to_string())
                .unwrap_or_else(|| String::from("-")),
        );
        let _ = ws.write_string(
            r,
            10,
            slot.and_then(|s| s.decoded.minor)
                .map(|m| m.to_string())
                .unwrap_or_else(|| String::from("-")),
        );
        let _ = ws.write_string(
            r,
            11,
            sanitize_formula_text(slot.map(|s| s.decoded.summary.as_str()).unwrap_or("-")),
        );
    }
    Ok(())
}

fn write_gateways_sheet(
    wb: &mut Workbook,
    header_fmt: &Format,
    fleet: &GatewayFleet,
) -> Result<(), String> {
    let ws = wb.add_worksheet();
    let _ = ws.set_name("Gateways");
    let headers = [
        "Gateway Key",
        "Alias",
        "Zone",
        "Status",
        "Model",
        "Uplink",
        "IP Address",
        "Firmware",
        "Rate (pkt/s)",
        "Peak (60s)",
        "Accept (60s)",
        "Dropped (60s)",
        "Accept %",
    ];
    for (col, title) in headers.iter().enumerate() {
        let _ = ws.write_string_with_format(0, col as u16, *title, header_fmt);
    }

    let list = fleet.list_summaries(current_epoch_ms());
    for (idx, gw) in list.iter().enumerate() {
        let r = (idx + 1) as u32;
        let _ = ws.write_string(r, 0, sanitize_formula_text(&gw.key));
        let _ = ws.write_string(r, 1, sanitize_formula_text(&gw.alias));
        let _ = ws.write_string(r, 2, sanitize_formula_text(&gw.zone));
        let _ = ws.write_string(r, 3, sanitize_formula_text(gw.status));
        let _ = ws.write_string(r, 4, sanitize_formula_text(&gw.model));
        let _ = ws.write_string(r, 5, sanitize_formula_text(&gw.uplink_mode));
        let _ = ws.write_string(r, 6, sanitize_formula_text(&gw.ip_addr));
        let _ = ws.write_string(r, 7, sanitize_formula_text(&gw.firm_ver));
        let _ = ws.write_number(r, 8, gw.current_pps as f64);
        let _ = ws.write_number(r, 9, gw.peak_pps_60s as f64);
        let _ = ws.write_number(r, 10, gw.accepted_60s as f64);
        let _ = ws.write_number(r, 11, gw.dropped_60s as f64);
        let _ = ws.write_string(r, 12, sanitize_formula_text(&gw.accept_pct_label));
    }
    Ok(())
}

fn write_rssi_sheet(
    wb: &mut Workbook,
    header_fmt: &Format,
    registry: &BeaconRegistry,
    mac: MacAddress,
    window_sec: u8,
    scope: &[GatewayKey],
) -> Result<(), String> {
    let series = registry.build_rssi_series(mac, window_sec, scope);
    let ws = wb.add_worksheet();
    let _ = ws.set_name("RSSI Telemetry");
    let headers = ["Beacon MAC", "Gateway", "Timestamp ISO", "RSSI (dBm)"];
    for (col, title) in headers.iter().enumerate() {
        let _ = ws.write_string_with_format(0, col as u16, *title, header_fmt);
    }
    let mut r = 1u32;
    for curve in &series.curves {
        for pt in &curve.points {
            let Some(rssi_val) = pt.rssi else {
                continue;
            };
            let ts_iso = chrono::DateTime::from_timestamp((pt.ts_ms / 1000) as i64, 0)
                .map(|dt| dt.to_rfc3339())
                .unwrap_or_else(|| String::from("-"));
            let _ = ws.write_string(r, 0, sanitize_formula_text(&series.mac));
            let _ = ws.write_string(r, 1, sanitize_formula_text(&curve.gateway_key));
            let _ = ws.write_string(r, 2, sanitize_formula_text(&ts_iso));
            let _ = ws.write_number(r, 3, f64::from(rssi_val));
            r += 1;
        }
    }
    Ok(())
}
