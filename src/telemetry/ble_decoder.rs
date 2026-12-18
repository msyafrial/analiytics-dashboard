use crate::telemetry::frame44::MqttBleFrame44;
use crate::telemetry::types::ProtocolKind;
use compact_str::{CompactString, format_compact};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DecodedField {
    pub key: &'static str,
    pub label: &'static str,
    pub value: CompactString,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DecodedBeacon {
    pub protocol: ProtocolKind,
    pub protocol_label: &'static str,
    pub vendor_class: &'static str,
    pub summary: CompactString,
    pub uuid: Option<CompactString>,
    pub major: Option<u16>,
    pub minor: Option<u16>,
    pub alarm_triggered: bool,
    pub fields: Vec<DecodedField>,
}

struct AdScanContext<'a> {
    local_name: Option<CompactString>,
    tx_power: Option<i8>,
    first_ad_type: Option<u8>,
    mfr_apple: Option<&'a [u8]>,
    svc_data: Vec<&'a [u8]>,
}

pub fn decode_ble_frame(frame: &MqttBleFrame44) -> DecodedBeacon {
    let ad_slice = frame.active_ad_slice();
    let ctx = scan_ad_structures(ad_slice);

    if let Some(decoded) = try_decode_service_protocols(frame, &ctx) {
        return decoded;
    }
    if let Some(mfr) = ctx.mfr_apple
        && let Some(decoded) = decode_ibeacon(mfr)
    {
        return decoded;
    }
    if let Some(name) = ctx.local_name {
        return build_minew_info(name);
    }
    build_raw_fallback(frame, &ctx)
}

fn scan_ad_structures(ad_slice: &[u8]) -> AdScanContext<'_> {
    let mut ctx = AdScanContext {
        local_name: None,
        tx_power: None,
        first_ad_type: None,
        mfr_apple: None,
        svc_data: Vec::new(),
    };

    let mut idx = 0usize;
    while idx < ad_slice.len() {
        let ad_len = usize::from(ad_slice[idx]);
        if ad_len == 0 {
            idx += 1;
            continue;
        }
        let Some(mut end) = idx.checked_add(1).and_then(|v| v.checked_add(ad_len)) else {
            break;
        };
        if end > ad_slice.len() {
            break;
        }
        let ad_type = ad_slice[idx + 1];
        if ad_type == 0x16
            && ad_len == 0x0C
            && ad_slice[idx + 2..end].starts_with(&[0xE0, 0xFE])
            && end + 5 <= ad_slice.len()
        {
            let next_len = usize::from(ad_slice[end + 3]);
            if next_len > 0
                && end + 4 + next_len <= ad_slice.len()
                && matches!(ad_slice[end + 4], 0x08 | 0x09)
            {
                end += 3;
            }
        }
        if ctx.first_ad_type.is_none() {
            ctx.first_ad_type = Some(ad_type);
        }
        let data = &ad_slice[idx + 2..end];
        record_ad_entry(&mut ctx, ad_type, data);
        idx = end;
    }
    ctx
}

fn record_ad_entry<'a>(ctx: &mut AdScanContext<'a>, ad_type: u8, data: &'a [u8]) {
    match ad_type {
        0x08 | 0x09 => {
            let clean = sanitize_ascii_text(data);
            if !clean.is_empty() {
                ctx.local_name = Some(clean);
            }
        }
        0x0A if !data.is_empty() => {
            ctx.tx_power = Some(data[0] as i8);
        }
        0x16 => ctx.svc_data.push(data),
        0xFF if data.starts_with(&[0x4C, 0x00, 0x02, 0x15]) => {
            ctx.mfr_apple = Some(data);
        }
        _ => {}
    }
}

fn try_decode_service_protocols(
    frame: &MqttBleFrame44,
    ctx: &AdScanContext<'_>,
) -> Option<DecodedBeacon> {
    for &data in &ctx.svc_data {
        if data.starts_with(&[0xE0, 0xFE])
            && let Some(d) = decode_moko_alarm(data, ctx.local_name.as_deref())
        {
            return Some(d);
        }
        if data.starts_with(&[0x00, 0xEA])
            && let Some(d) = decode_moko_sensor(data, frame.mac, ctx.tx_power)
        {
            return Some(d);
        }
        if data.starts_with(&[0xAB, 0xFE]) && data.len() >= 3 {
            let d = match data[2] {
                0x40 => {
                    decode_moko_device(data, frame.mac, ctx.tx_power, ctx.local_name.as_deref())
                }
                0x50 => decode_moko_ibeacon(data, ctx.tx_power),
                0x60 => decode_moko_acc(data, frame.mac, ctx.tx_power),
                0x70 => decode_moko_th(data, frame.mac, ctx.tx_power),
                _ => None,
            };
            if d.is_some() {
                return d;
            }
        }
        if data.starts_with(&[0xAA, 0xFE]) && data.len() >= 3 {
            let d = match data[2] {
                0x00 => decode_eddy_uid(data),
                0x10 => decode_eddy_url(data),
                0x20 => decode_eddy_tlm(data),
                _ => None,
            };
            if d.is_some() {
                return d;
            }
        }
        if let Some(d) = decode_minew_ext(data) {
            return Some(d);
        }
    }
    None
}

fn decode_moko_alarm(data: &[u8], local_name: Option<&str>) -> Option<DecodedBeacon> {
    if data.len() < 9 {
        return None;
    }
    let frame_type = data[2];
    let mode = match frame_type {
        0x20 => CompactString::const_new("Single Press"),
        0x21 => CompactString::const_new("Double Press"),
        0x22 => CompactString::const_new("Long Press"),
        0x23 => CompactString::const_new("Inactivity"),
        other => format_compact!("Mode 0x{other:02X}"),
    };
    let flag = data[3];
    let triggered = (flag & 0x02) != 0;
    let sub_triggered = (flag & 0x04) != 0;
    let status = if triggered {
        "TRIGGERED"
    } else if sub_triggered {
        "SUB_TRIGGERED"
    } else {
        "Standby"
    };
    let pwd = if (flag & 0x01) != 0 { "ON" } else { "OFF" };
    let count = u16::from_be_bytes([data[4], data[5]]);
    let (dev_id, fw) = if data.len() >= 13 {
        (
            fmt_hex_upper(&data[6..12]),
            format_compact!("0x{:02X}", data[12]),
        )
    } else {
        let fw = data
            .get(9)
            .map(|b| format_compact!("0x{b:02X}"))
            .unwrap_or_else(|| CompactString::const_new("-"));
        (fmt_hex_upper(&data[6..9]), fw)
    };
    let name = local_name
        .map(CompactString::from)
        .unwrap_or_else(|| CompactString::const_new("-"));

    let fields = vec![
        field("mode", "Mode", mode.clone()),
        field("status", "Status", CompactString::const_new(status)),
        field("count", "Count", format_compact!("{count}")),
        field("deviceId", "Device ID", dev_id),
        field("firmware", "Firmware", fw),
        field("password", "Password", CompactString::const_new(pwd)),
        field("name", "Name", name),
    ];

    Some(DecodedBeacon {
        protocol: ProtocolKind::MokoAlarm,
        protocol_label: ProtocolKind::MokoAlarm.label(),
        vendor_class: ProtocolKind::MokoAlarm.vendor_class(),
        summary: format_compact!("{mode} · {status} · #{count}"),
        uuid: None,
        major: None,
        minor: None,
        alarm_triggered: triggered,
        fields,
    })
}

fn decode_moko_sensor(
    data: &[u8],
    frame_mac: crate::telemetry::types::MacAddress,
    tx_power: Option<i8>,
) -> Option<DecodedBeacon> {
    if data.len() < 17 {
        return None;
    }
    let scale = match data[3] {
        1 => "±4g",
        2 => "±8g",
        3 => "±16g",
        _ => "±2g",
    };
    let threshold = u16::from_be_bytes([data[4], data[5]]);
    let ax = i16::from_be_bytes([data[6], data[7]]);
    let ay = i16::from_be_bytes([data[8], data[9]]);
    let az = i16::from_be_bytes([data[10], data[11]]);
    let temp = f64::from(i16::from_be_bytes([data[12], data[13]])) * 0.1;
    let ranging = data[14] as i8;
    let raw_b = u16::from_be_bytes([data[15], data[16]]);
    let battery = format_moko_battery(raw_b);
    let mac = extract_embedded_mac(data, 17, frame_mac);

    let mut fields = vec![
        field("battery", "Battery", battery),
        field("temp", "Temp", format_compact!("{temp:.1} °C")),
        field("accel", "Accel", format_compact!("X:{ax} Y:{ay} Z:{az} mg")),
        field("scale", "Scale", CompactString::const_new(scale)),
        field("threshold", "Threshold", format_compact!("{threshold} mg")),
        field("ranging", "Ranging", format_compact!("{ranging} dBm")),
        field("mac", "MAC", mac),
    ];
    push_tx_power(&mut fields, tx_power);

    Some(DecodedBeacon {
        protocol: ProtocolKind::MokoSensor,
        protocol_label: ProtocolKind::MokoSensor.label(),
        vendor_class: ProtocolKind::MokoSensor.vendor_class(),
        summary: format_compact!("{temp:.1} °C · Z:{az} mg"),
        uuid: None,
        major: None,
        minor: None,
        alarm_triggered: false,
        fields,
    })
}

fn decode_moko_device(
    data: &[u8],
    frame_mac: crate::telemetry::types::MacAddress,
    tx_power: Option<i8>,
    local_name: Option<&str>,
) -> Option<DecodedBeacon> {
    if data.len() < 17 {
        return None;
    }
    let ranging = data[3] as i8;
    let interval = u32::from(data[4]) * 100;
    let vb = u16::from_be_bytes([data[5], data[6]]);
    let battery = if vb > 1000 {
        format_compact!("{vb} mV")
    } else {
        CompactString::const_new("-")
    };
    let light_sensor = if (data[7] & 0x04) != 0 {
        "Equipped"
    } else {
        "None"
    };
    let connectable = if (data[8] & 0x01) != 0 { "Yes" } else { "No" };
    let light = if (data[8] & 0x02) != 0 {
        "Detected"
    } else {
        "None"
    };
    let mac = extract_embedded_mac(data, 9, frame_mac);
    let fw_type = match data[15] {
        1 => "BXP-D",
        2 => "BXP-TLA",
        _ => "BXP-C",
    };
    let fw_ver = data[16];
    let firmware = format_compact!("{fw_type} v{}.{}", (fw_ver >> 4) & 0x0F, fw_ver & 0x0F);
    let name = local_name
        .map(CompactString::from)
        .unwrap_or_else(|| CompactString::const_new("-"));

    let mut fields = vec![
        field("battery", "Battery", battery.clone()),
        field("firmware", "Firmware", firmware.clone()),
        field(
            "lightSensor",
            "Light sensor",
            CompactString::const_new(light_sensor),
        ),
        field("light", "Light", CompactString::const_new(light)),
        field(
            "connectable",
            "Connectable",
            CompactString::const_new(connectable),
        ),
        field("interval", "Interval", format_compact!("{interval} ms")),
        field("ranging", "Ranging", format_compact!("{ranging} dBm")),
        field("mac", "MAC", mac),
    ];
    push_tx_power(&mut fields, tx_power);
    fields.push(field("name", "Name", name));

    Some(DecodedBeacon {
        protocol: ProtocolKind::MokoDevice,
        protocol_label: ProtocolKind::MokoDevice.label(),
        vendor_class: ProtocolKind::MokoDevice.vendor_class(),
        summary: format_compact!("{firmware} · {battery}"),
        uuid: None,
        major: None,
        minor: None,
        alarm_triggered: false,
        fields,
    })
}

fn decode_moko_ibeacon(data: &[u8], tx_power: Option<i8>) -> Option<DecodedBeacon> {
    if data.len() < 25 {
        return None;
    }
    let ranging = data[3] as i8;
    let interval = u32::from(data[4]) * 100;
    let uuid = fmt_uuid(&data[5..21]);
    let major = u16::from_be_bytes([data[21], data[22]]);
    let minor = u16::from_be_bytes([data[23], data[24]]);

    let mut fields = vec![
        field("interval", "Interval", format_compact!("{interval} ms")),
        field("major", "Major", format_compact!("{major}")),
        field("minor", "Minor", format_compact!("{minor}")),
        field("uuid", "UUID", uuid.clone()),
        field("ranging", "Ranging", format_compact!("{ranging} dBm")),
    ];
    push_tx_power(&mut fields, tx_power);

    Some(DecodedBeacon {
        protocol: ProtocolKind::MokoIbeacon,
        protocol_label: ProtocolKind::MokoIbeacon.label(),
        vendor_class: ProtocolKind::MokoIbeacon.vendor_class(),
        summary: format_compact!("Maj {major} · Min {minor}"),
        uuid: Some(uuid),
        major: Some(major),
        minor: Some(minor),
        alarm_triggered: false,
        fields,
    })
}

fn decode_moko_acc(
    data: &[u8],
    frame_mac: crate::telemetry::types::MacAddress,
    tx_power: Option<i8>,
) -> Option<DecodedBeacon> {
    if data.len() < 16 {
        return None;
    }
    let ranging = data[3] as i8;
    let interval = u32::from(data[4]) * 100;
    let rate = match data[5] {
        0 => "1Hz",
        1 => "10Hz",
        2 => "25Hz",
        3 => "50Hz",
        _ => "100Hz",
    };
    let (scale, factor) = match data[6] {
        1 => ("±4g", 2i32),
        2 => ("±8g", 4i32),
        3 => ("±16g", 12i32),
        _ => ("±2g", 1i32),
    };
    let threshold = f64::from(data[7]) * 0.1;
    let ax = calc_moko_acc(u16::from_be_bytes([data[8], data[9]]), factor);
    let ay = calc_moko_acc(u16::from_be_bytes([data[10], data[11]]), factor);
    let az = calc_moko_acc(u16::from_be_bytes([data[12], data[13]]), factor);
    let vb = u16::from_be_bytes([data[14], data[15]]);
    let battery = if vb > 1000 {
        format_compact!("{vb} mV")
    } else {
        CompactString::const_new("-")
    };
    let mac = extract_embedded_mac(data, 17, frame_mac);

    let mut fields = vec![
        field("accel", "Accel", format_compact!("X:{ax} Y:{ay} Z:{az} mg")),
        field("scale", "Scale", CompactString::const_new(scale)),
        field("rate", "Rate", CompactString::const_new(rate)),
        field("threshold", "Threshold", format_compact!("{threshold:.1}g")),
        field("battery", "Battery", battery),
        field("interval", "Interval", format_compact!("{interval} ms")),
        field("ranging", "Ranging", format_compact!("{ranging} dBm")),
        field("mac", "MAC", mac),
    ];
    push_tx_power(&mut fields, tx_power);

    Some(DecodedBeacon {
        protocol: ProtocolKind::MokoAcc,
        protocol_label: ProtocolKind::MokoAcc.label(),
        vendor_class: ProtocolKind::MokoAcc.vendor_class(),
        summary: format_compact!("X:{ax} Y:{ay} Z:{az} mg"),
        uuid: None,
        major: None,
        minor: None,
        alarm_triggered: false,
        fields,
    })
}

fn decode_moko_th(
    data: &[u8],
    frame_mac: crate::telemetry::types::MacAddress,
    tx_power: Option<i8>,
) -> Option<DecodedBeacon> {
    if data.len() < 11 {
        return None;
    }
    let ranging = data[3] as i8;
    let interval = u32::from(data[4]) * 100;
    let temp = f64::from(i16::from_be_bytes([data[5], data[6]])) * 0.1;
    let humidity = f64::from(u16::from_be_bytes([data[7], data[8]])) * 0.1;
    let vb = u16::from_be_bytes([data[9], data[10]]);
    let battery = if vb > 1000 {
        format_compact!("{vb} mV")
    } else {
        CompactString::const_new("-")
    };
    let mac = extract_embedded_mac(data, 12, frame_mac);

    let mut fields = vec![
        field("temp", "Temp", format_compact!("{temp:.1} °C")),
        field("humidity", "Humidity", format_compact!("{humidity:.1}%")),
        field("battery", "Battery", battery),
        field("interval", "Interval", format_compact!("{interval} ms")),
        field("ranging", "Ranging", format_compact!("{ranging} dBm")),
        field("mac", "MAC", mac),
    ];
    push_tx_power(&mut fields, tx_power);

    Some(DecodedBeacon {
        protocol: ProtocolKind::MokoTh,
        protocol_label: ProtocolKind::MokoTh.label(),
        vendor_class: ProtocolKind::MokoTh.vendor_class(),
        summary: format_compact!("{temp:.1} °C · {humidity:.1}%"),
        uuid: None,
        major: None,
        minor: None,
        alarm_triggered: false,
        fields,
    })
}

fn decode_ibeacon(data: &[u8]) -> Option<DecodedBeacon> {
    if data.len() < 25 || !data.starts_with(&[0x4C, 0x00, 0x02, 0x15]) {
        return None;
    }
    let uuid = fmt_uuid(&data[4..20]);
    let major = u16::from_be_bytes([data[20], data[21]]);
    let minor = u16::from_be_bytes([data[22], data[23]]);
    let ranging = data[24] as i8;

    let fields = vec![
        field("uuid", "UUID", uuid.clone()),
        field("major", "Major", format_compact!("{major}")),
        field("minor", "Minor", format_compact!("{minor}")),
        field("ranging", "Ranging", format_compact!("{ranging} dBm")),
    ];

    Some(DecodedBeacon {
        protocol: ProtocolKind::Ibeacon,
        protocol_label: ProtocolKind::Ibeacon.label(),
        vendor_class: ProtocolKind::Ibeacon.vendor_class(),
        summary: format_compact!("Maj {major} · Min {minor}"),
        uuid: Some(uuid),
        major: Some(major),
        minor: Some(minor),
        alarm_triggered: false,
        fields,
    })
}

fn decode_minew_ext(data: &[u8]) -> Option<DecodedBeacon> {
    let payload = if data.starts_with(&[0xE1, 0xFF]) && data.len() >= 24 {
        &data[2..]
    } else if data.len() >= 22
        && !data.starts_with(&[0xAA, 0xFE])
        && !data.starts_with(&[0xAB, 0xFE])
        && !data.starts_with(&[0x00, 0xEA])
        && !data.starts_with(&[0xE0, 0xFE])
    {
        data
    } else {
        return None;
    };

    if payload.len() < 22 {
        return None;
    }
    let uuid = fmt_uuid(&payload[0..16]);
    let major = u16::from_be_bytes([payload[16], payload[17]]);
    let minor = u16::from_be_bytes([payload[18], payload[19]]);
    let ranging = payload[20] as i8;
    let battery = payload[21];

    let fields = vec![
        field("uuid", "UUID", uuid.clone()),
        field("major", "Major", format_compact!("{major}")),
        field("minor", "Minor", format_compact!("{minor}")),
        field("battery", "Battery", format_compact!("{battery}%")),
        field("ranging", "Ranging", format_compact!("{ranging} dBm")),
    ];

    Some(DecodedBeacon {
        protocol: ProtocolKind::MinewExt,
        protocol_label: ProtocolKind::MinewExt.label(),
        vendor_class: ProtocolKind::MinewExt.vendor_class(),
        summary: format_compact!("Maj {major} · Min {minor} · {battery}%"),
        uuid: Some(uuid),
        major: Some(major),
        minor: Some(minor),
        alarm_triggered: false,
        fields,
    })
}

fn decode_eddy_uid(data: &[u8]) -> Option<DecodedBeacon> {
    if data.len() < 20 {
        return None;
    }
    let ranging = data[3] as i8;
    let namespace = fmt_hex_upper(&data[4..14]);
    let instance = fmt_hex_upper(&data[14..20]);

    let fields = vec![
        field("type", "Type", CompactString::const_new("UID")),
        field("namespace", "Namespace", namespace.clone()),
        field("instance", "Instance", instance.clone()),
        field("ranging", "Ranging", format_compact!("{ranging} dBm")),
    ];

    Some(DecodedBeacon {
        protocol: ProtocolKind::EddyUid,
        protocol_label: ProtocolKind::EddyUid.label(),
        vendor_class: ProtocolKind::EddyUid.vendor_class(),
        summary: format_compact!("{namespace} · {instance}"),
        uuid: Some(namespace),
        major: None,
        minor: None,
        alarm_triggered: false,
        fields,
    })
}

fn decode_eddy_url(data: &[u8]) -> Option<DecodedBeacon> {
    if data.len() < 5 {
        return None;
    }
    let ranging = data[3] as i8;
    let scheme = match data[4] {
        0 => "http://www.",
        1 => "https://www.",
        2 => "http://",
        3 => "https://",
        _ => return None,
    };

    const SUFFIXES: [&str; 14] = [
        ".com/", ".org/", ".edu/", ".net/", ".info/", ".biz/", ".gov/", ".com", ".org", ".edu",
        ".net", ".info", ".biz", ".gov",
    ];

    let mut url = CompactString::from(scheme);
    for &b in &data[5..] {
        if let Some(sfx) = SUFFIXES.get(usize::from(b)) {
            url.push_str(sfx);
        } else if (0x21..=0x7E).contains(&b) {
            url.push(char::from(b));
        }
    }

    let safe_url = if url.starts_with("http://") || url.starts_with("https://") {
        url
    } else {
        CompactString::const_new("-")
    };

    let fields = vec![
        field("type", "Type", CompactString::const_new("URL")),
        field("url", "URL", safe_url.clone()),
        field("ranging", "Ranging", format_compact!("{ranging} dBm")),
    ];

    Some(DecodedBeacon {
        protocol: ProtocolKind::EddyUrl,
        protocol_label: ProtocolKind::EddyUrl.label(),
        vendor_class: ProtocolKind::EddyUrl.vendor_class(),
        summary: safe_url,
        uuid: None,
        major: None,
        minor: None,
        alarm_triggered: false,
        fields,
    })
}

fn decode_eddy_tlm(data: &[u8]) -> Option<DecodedBeacon> {
    if data.len() < 16 {
        return None;
    }
    let ver = data[3];
    let vbatt = u16::from_be_bytes([data[4], data[5]]);
    let temp = f64::from(i16::from_be_bytes([data[6], data[7]])) / 256.0;
    let adv_count = u32::from_be_bytes([data[8], data[9], data[10], data[11]]);
    let sec10 = u32::from_be_bytes([data[12], data[13], data[14], data[15]]);
    let tot_sec = sec10 / 10;
    let hrs = tot_sec / 3600;
    let mins = (tot_sec % 3600) / 60;
    let secs = tot_sec % 60;

    let battery = if vbatt > 500 {
        format_compact!("{vbatt} mV")
    } else {
        CompactString::const_new("-")
    };

    let fields = vec![
        field("type", "Type", format_compact!("TLM v{ver}")),
        field("battery", "Battery", battery.clone()),
        field("temp", "Temp", format_compact!("{temp:.1} °C")),
        field("advCount", "Adv count", format_compact!("{adv_count}")),
        field(
            "uptime",
            "Uptime",
            format_compact!("{hrs:02}:{mins:02}:{secs:02}"),
        ),
    ];

    Some(DecodedBeacon {
        protocol: ProtocolKind::EddyTlm,
        protocol_label: ProtocolKind::EddyTlm.label(),
        vendor_class: ProtocolKind::EddyTlm.vendor_class(),
        summary: format_compact!("{temp:.1} °C · {battery}"),
        uuid: None,
        major: None,
        minor: None,
        alarm_triggered: false,
        fields,
    })
}

fn build_minew_info(name: CompactString) -> DecodedBeacon {
    let fields = vec![field("name", "Name", name.clone())];
    DecodedBeacon {
        protocol: ProtocolKind::MinewInfo,
        protocol_label: ProtocolKind::MinewInfo.label(),
        vendor_class: ProtocolKind::MinewInfo.vendor_class(),
        summary: name,
        uuid: None,
        major: None,
        minor: None,
        alarm_triggered: false,
        fields,
    }
}

fn build_raw_fallback(frame: &MqttBleFrame44, ctx: &AdScanContext<'_>) -> DecodedBeacon {
    let pdu = frame.pdu_label();
    let ad_type = ctx
        .first_ad_type
        .map(|t| format_compact!("0x{t:02X}"))
        .unwrap_or_else(|| CompactString::const_new("-"));
    let len = format_compact!("{} bytes", frame.payload_len);

    let fields = vec![
        field("advType", "AdvType", pdu.clone()),
        field("length", "Length", len.clone()),
        field("adType", "AD Type", ad_type.clone()),
    ];

    DecodedBeacon {
        protocol: ProtocolKind::Raw,
        protocol_label: ProtocolKind::Raw.label(),
        vendor_class: ProtocolKind::Raw.vendor_class(),
        summary: format_compact!("{pdu} · {ad_type} · {len}"),
        uuid: None,
        major: None,
        minor: None,
        alarm_triggered: false,
        fields,
    }
}

// MOKO BXP 12-bit signed left-justified two's complement acceleration conversion.
fn calc_moko_acc(raw: u16, scale_factor: i32) -> i32 {
    let shifted = i32::from(raw >> 4);
    if raw < 0x8000 {
        shifted * scale_factor
    } else {
        (shifted - 0x1000) * scale_factor
    }
}

fn format_moko_battery(raw_b: u16) -> CompactString {
    if raw_b > 100 {
        let clamped = i32::from(raw_b).saturating_sub(2200).clamp(0, 800);
        let pct = (clamped * 100 + 400) / 800;
        format_compact!("{raw_b} mV ({pct}%)")
    } else {
        format_compact!("{raw_b}%")
    }
}

fn extract_embedded_mac(
    data: &[u8],
    offset: usize,
    fallback: crate::telemetry::types::MacAddress,
) -> CompactString {
    let Some(end) = offset.checked_add(6) else {
        return fallback.to_compact();
    };
    if data.len() >= end {
        let m = crate::telemetry::types::MacAddress([
            data[offset],
            data[offset + 1],
            data[offset + 2],
            data[offset + 3],
            data[offset + 4],
            data[offset + 5],
        ]);
        return m.to_compact();
    }
    fallback.to_compact()
}

fn push_tx_power(fields: &mut Vec<DecodedField>, tx_power: Option<i8>) {
    if let Some(pwr) = tx_power {
        fields.push(field("txPower", "Tx Power", format_compact!("{pwr} dBm")));
    }
}

fn sanitize_ascii_text(bytes: &[u8]) -> CompactString {
    let mut out = CompactString::new("");
    for &b in bytes {
        if (0x20..=0x7E).contains(&b) {
            out.push(char::from(b));
        }
    }
    out
}

fn fmt_uuid(b: &[u8]) -> CompactString {
    if b.len() < 16 {
        return CompactString::const_new("-");
    }
    format_compact!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    )
}

fn fmt_hex_upper(bytes: &[u8]) -> CompactString {
    let mut out = CompactString::new("");
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{b:02X}");
    }
    out
}

fn field(key: &'static str, label: &'static str, value: CompactString) -> DecodedField {
    DecodedField { key, label, value }
}
