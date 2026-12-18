use crate::security::csv_sanitizer::sanitize_formula_text;
use crate::telemetry::gateway_fleet::{GatewayFleet, current_epoch_ms};
use crate::telemetry::reader::fleet::ReaderFleet;
use crate::telemetry::reader::registry::{
    ReaderBeaconKey, ReaderBeaconRegistry, entry_rate_ppm as reader_entry_rate_ppm,
};
use crate::telemetry::registry::{BeaconRegistry, entry_rate_ppm};
use crate::telemetry::types::{GatewayKey, MacAddress};
use rust_xlsxwriter::{Format, Workbook};

pub fn build_telemetry_workbook(
    fleet: &GatewayFleet,
    registry: &BeaconRegistry,
    scope: Option<&GatewayKey>,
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
    scope: Option<&GatewayKey>,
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
    scope: Option<&GatewayKey>,
) -> Result<(), String> {
    let series = registry.build_rssi_series(mac, window_sec, scope, true);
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
