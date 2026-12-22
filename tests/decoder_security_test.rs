use app::security::cmd_signer::{GatewayCommandKind, sign_gateway_command};
use app::security::crypto_box::CryptoBox;
use app::security::csv_sanitizer::sanitize_formula_text;
use app::security::ssrf::{SsrfPolicy, is_always_blocked_ip, validate_socket_addr};
use app::security::topic_guard::{
    DemuxedTopic, ReaderTopicPolicy, build_subscriptions, demux_mqtt_topic,
    demux_mqtt_topic_with_reader,
};
use app::telemetry::ble_decoder::decode_ble_frame;
use app::telemetry::filter_engine::ActiveFilterRules;
use app::telemetry::frame44::{FrameDecodeError, MqttBleFrame44};
use app::telemetry::reader::parser::{ReaderBeaconFrame, ReaderDecodeError, parse_reader_hb_code};
use app::telemetry::reader::registry::{
    ReaderBeaconKey, ReaderBeaconRegistry, ReaderFilterRules, ReaderUniqueQuery,
};
use app::telemetry::registry::{
    BeaconRegistry, CompactRssi, UniqueIbeaconPageQuery, UniquePageQuery, expand_rssi_ring,
};
use app::telemetry::ring_buffer::CircularRingBuffer;
use app::telemetry::types::{
    DropReason, EpochSec, GatewayId, GatewayKey, MacAddress, ProtocolKind, RssiDbm, TopicPrefix,
};
use secrecy::ExposeSecret;
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

fn frame_with_ad(ad_hex: &str) -> MqttBleFrame44 {
    let bytes = hex::decode(ad_hex).expect("valid hex fixture");
    let mut ad = [0u8; 31];
    let len = bytes.len().min(31);
    ad[..len].copy_from_slice(&bytes[..len]);
    MqttBleFrame44 {
        timestamp: EpochSec(1_765_000_000),
        mac: MacAddress([0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]),
        pdu_type: 0,
        rssi: RssiDbm(-61),
        payload_len: len as u8,
        ad_payload: ad,
    }
}

fn find_field<'a>(
    decoded: &'a app::telemetry::ble_decoder::DecodedBeacon,
    key: &str,
) -> Option<&'a str> {
    decoded
        .fields
        .iter()
        .find(|f| f.key == key)
        .map(|f| f.value.as_str())
}

#[test]
fn decodes_all_12_official_docs_vectors_plus_raw() {
    // 1. iBeacon
    let ibc = decode_ble_frame(&frame_with_ad(
        "0201061AFF4C000215FDA50693A4E24FB1AFCFC6EB0764782527114CB9C500",
    ));
    assert_eq!(ibc.protocol, ProtocolKind::Ibeacon);
    assert_eq!(
        find_field(&ibc, "uuid"),
        Some("FDA50693-A4E2-4FB1-AFCF-C6EB07647825")
    );
    assert_eq!(find_field(&ibc, "major"), Some("10001"));
    assert_eq!(find_field(&ibc, "minor"), Some("19641"));
    assert_eq!(find_field(&ibc, "ranging"), Some("-59 dBm"));

    // 2. Minew Ext
    let m_ext = decode_ble_frame(&frame_with_ad(
        "0201061A16E1FFE2C56DB5DFFB48D2B060D0F5A71096E007D00064C2620000",
    ));
    assert_eq!(m_ext.protocol, ProtocolKind::MinewExt);
    assert_eq!(find_field(&m_ext, "major"), Some("2000"));
    assert_eq!(find_field(&m_ext, "minor"), Some("100"));
    assert_eq!(find_field(&m_ext, "battery"), Some("98%"));

    // 3. Minew Info
    let m_info = decode_ble_frame(&frame_with_ad("0201060D094D696E65775F426561636F6E"));
    assert_eq!(m_info.protocol, ProtocolKind::MinewInfo);
    assert_eq!(find_field(&m_info, "name"), Some("Minew_Beacon"));

    // 4. Eddystone-UID
    let uid = decode_ble_frame(&frame_with_ad(
        "0201060303AAFE1716AAFE00EEEDD1EBEAC04E5DEF0123A1B2C3D4E5F60000",
    ));
    assert_eq!(uid.protocol, ProtocolKind::EddyUid);
    assert_eq!(find_field(&uid, "namespace"), Some("EDD1EBEAC04E5DEF0123"));
    assert_eq!(find_field(&uid, "instance"), Some("A1B2C3D4E5F6"));
    assert_eq!(find_field(&uid, "ranging"), Some("-18 dBm"));

    // 5. Eddystone-URL
    let url = decode_ble_frame(&frame_with_ad(
        "0201060303AAFE0F16AAFE10EA036375626561636F6E07",
    ));
    assert_eq!(url.protocol, ProtocolKind::EddyUrl);
    assert_eq!(find_field(&url, "url"), Some("https://cubeacon.com"));
    assert_eq!(find_field(&url, "ranging"), Some("-22 dBm"));

    // 6. Eddystone-TLM
    let tlm = decode_ble_frame(&frame_with_ad(
        "0201060303AAFE1116AAFE20000C870D8000000E0800008C45000000000000",
    ));
    assert_eq!(tlm.protocol, ProtocolKind::EddyTlm);
    assert_eq!(find_field(&tlm, "battery"), Some("3207 mV"));
    assert_eq!(find_field(&tlm, "temp"), Some("13.5 °C"));
    assert_eq!(find_field(&tlm, "advCount"), Some("3592"));
    assert_eq!(find_field(&tlm, "uptime"), Some("00:59:50"));

    // 7. MOKO Alarm (docs.html 0C16 variant + compliant 0F16 variant)
    let alarm = decode_ble_frame(&frame_with_ad(
        "0201060C16E0FE20020005C3000014ADF601000A094D4B20427574746F6E00",
    ));
    assert_eq!(alarm.protocol, ProtocolKind::MokoAlarm);
    assert!(alarm.alarm_triggered);
    assert_eq!(find_field(&alarm, "mode"), Some("Single Press"));
    assert_eq!(find_field(&alarm, "status"), Some("TRIGGERED"));
    assert_eq!(find_field(&alarm, "count"), Some("5"));
    assert_eq!(find_field(&alarm, "name"), Some("MK Button"));

    let alarm_std = decode_ble_frame(&frame_with_ad(
        "0201060F16E0FE20020005C3000014ADF601000A094D4B20427574746F6E00",
    ));
    assert_eq!(alarm_std.protocol, ProtocolKind::MokoAlarm);
    assert_eq!(find_field(&alarm_std, "name"), Some("MK Button"));

    // 8. MOKO Sensor
    let sensor = decode_ble_frame(&frame_with_ad(
        "181600EA0000000A0000000003E800FAC50BB8C3000014ADF6020A00",
    ));
    assert_eq!(sensor.protocol, ProtocolKind::MokoSensor);
    assert_eq!(find_field(&sensor, "temp"), Some("25.0 °C"));
    assert_eq!(find_field(&sensor, "accel"), Some("X:0 Y:0 Z:1000 mg"));
    assert_eq!(find_field(&sensor, "battery"), Some("3000 mV (100%)"));

    // 9. MOKO Device
    let dev = decode_ble_frame(&frame_with_ad(
        "020106020A001216ABFE40000A0C4D0403DD12B6C5BA6D0020",
    ));
    assert_eq!(dev.protocol, ProtocolKind::MokoDevice);
    assert_eq!(find_field(&dev, "firmware"), Some("BXP-C v2.0"));
    assert_eq!(find_field(&dev, "battery"), Some("3149 mV"));
    assert_eq!(find_field(&dev, "light"), Some("Detected"));

    // 10. MOKO iBeacon
    let m_ibc = decode_ble_frame(&frame_with_ad(
        "020A001A16ABFE50C50A000102030405060708090A0B0C0D0E0F0001000100",
    ));
    assert_eq!(m_ibc.protocol, ProtocolKind::MokoIbeacon);
    assert_eq!(find_field(&m_ibc, "major"), Some("1"));
    assert_eq!(find_field(&m_ibc, "minor"), Some("1"));
    assert_eq!(find_field(&m_ibc, "ranging"), Some("-59 dBm"));

    // 11. MOKO 3-Axis Acc
    let acc = decode_ble_frame(&frame_with_ad(
        "020106020A001816ABFE60000A010001FEC0FEC0C3C00C4500DD12B6C5BA6D",
    ));
    assert_eq!(acc.protocol, ProtocolKind::MokoAcc);
    assert_eq!(find_field(&acc, "accel"), Some("X:-20 Y:-20 Z:-964 mg"));
    assert_eq!(find_field(&acc, "rate"), Some("10Hz"));
    assert_eq!(find_field(&acc, "battery"), Some("3141 mV"));

    // 12. MOKO Temp & Humidity
    let th = decode_ble_frame(&frame_with_ad(
        "020106020A001316ABFE70000A00C801370C2B03D916E3A62095",
    ));
    assert_eq!(th.protocol, ProtocolKind::MokoTh);
    assert_eq!(find_field(&th, "temp"), Some("20.0 °C"));
    assert_eq!(find_field(&th, "humidity"), Some("31.1%"));
    assert_eq!(find_field(&th, "battery"), Some("3115 mV"));

    // 13. Raw Fallback
    let raw = decode_ble_frame(&frame_with_ad("02010603FF1234"));
    assert_eq!(raw.protocol, ProtocolKind::Raw);
}

#[test]
fn rejects_malformed_lengths_and_unsafe_urls() {
    let mut bad = [0u8; 44];
    bad[12] = 99;
    assert_eq!(
        MqttBleFrame44::parse_single(&bad),
        Err(FrameDecodeError::MalformedAdLength(99))
    );

    let xss_name = decode_ble_frame(&frame_with_ad("0F093C7363726970743E613C2F73633E"));
    assert_eq!(xss_name.protocol, ProtocolKind::MinewInfo);
    assert_eq!(find_field(&xss_name, "name"), Some("<script>a</sc>"));

    let invalid_scheme_code = decode_ble_frame(&frame_with_ad("0816AAFE1000056A616263"));
    assert_eq!(invalid_scheme_code.protocol, ProtocolKind::Raw);
}

#[test]
fn validates_security_guards() {
    let prefixes = vec![
        TopicPrefix::parse("ar").expect("ar"),
        TopicPrefix::parse("sg").expect("sg"),
    ];
    assert!(matches!(
        demux_mqtt_topic("ar/data/gw-lobby-01", &prefixes),
        Some(DemuxedTopic::Data { .. })
    ));
    assert!(demux_mqtt_topic("$SYS/broker/uptime", &prefixes).is_none());
    assert!(demux_mqtt_topic("ar/data/+", &prefixes).is_none());
    assert!(demux_mqtt_topic("ar/#", &prefixes).is_none());
    assert!(demux_mqtt_topic("evil/data/gw-01", &prefixes).is_none());

    assert!(is_always_blocked_ip(IpAddr::V4(Ipv4Addr::new(
        169, 254, 169, 254
    ))));
    assert!(is_always_blocked_ip(IpAddr::V4(Ipv4Addr::new(
        100, 64, 0, 1
    ))));
    let strict = SsrfPolicy::from_allow_localhost(false);
    let local_1883 = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 1883);
    assert!(validate_socket_addr(&local_1883, &strict).is_err());

    let cbox = CryptoBox::from_app_key("super_secret_test_key_material_32b").expect("key");
    let enc = cbox.encrypt("mqtt-pass-123").expect("enc");
    assert_ne!(enc, "mqtt-pass-123");
    assert_eq!(
        cbox.decrypt(&enc).expect("dec").expose_secret(),
        "mqtt-pass-123"
    );

    let sig = sign_gateway_command("admin", "secret", GatewayCommandKind::Ping, 42);
    assert_eq!(sig.len(), 64);

    assert_eq!(
        sanitize_formula_text("=CMD|' /C calc'!A0"),
        "'=CMD|' /C calc'!A0"
    );
    assert_eq!(sanitize_formula_text("CubeaconTag"), "CubeaconTag");
}

#[test]
fn evaluates_filter_rules_accurately() {
    let frame = frame_with_ad("0201061AFF4C000215FDA50693A4E24FB1AFCFC6EB0764782527114CB9C500");
    let decoded = decode_ble_frame(&frame);
    let rules = ActiveFilterRules {
        rssi_min: -50,
        ..Default::default()
    };
    assert_eq!(
        rules.evaluate(&frame, &decoded, 1_765_000_010),
        Err(DropReason::RssiThreshold)
    );
}

#[test]
fn maintains_stable_first_seen_order_and_evicts_after_5_minutes() {
    let registry = BeaconRegistry::new(128);
    let prefix = TopicPrefix::parse("ar").expect("ar");
    let gw_a = GatewayKey::new(
        prefix.clone(),
        GatewayId::parse("gw-lobby-01").expect("gw1"),
    );
    let gw_b = GatewayKey::new(prefix, GatewayId::parse("gw-dock-04").expect("gw2"));

    let mut frame_a =
        frame_with_ad("0201061AFF4C000215FDA50693A4E24FB1AFCFC6EB0764782527114CB9C500");
    frame_a.mac = MacAddress([0xAA, 0x00, 0x00, 0x00, 0x00, 0x01]);
    frame_a.rssi = RssiDbm(-62);

    let mut frame_b = frame_a;
    frame_b.mac = MacAddress([0xAA, 0x00, 0x00, 0x00, 0x00, 0x02]);
    frame_b.rssi = RssiDbm(-58);

    let mut frame_c = frame_a;
    frame_c.mac = MacAddress([0xAA, 0x00, 0x00, 0x00, 0x00, 0x03]);
    frame_c.rssi = RssiDbm(-64);

    let dec = decode_ble_frame(&frame_a);
    registry.record_accepted(&gw_b, &frame_a, dec.clone(), 1_000);
    registry.record_accepted(&gw_a, &frame_a, dec.clone(), 1_500);
    registry.record_accepted(&gw_a, &frame_b, dec.clone(), 2_000);
    registry.record_accepted(&gw_a, &frame_c, dec.clone(), 3_000);

    // Later packets arriving out of discovery order must never reorder Unique Beacons or MAC options.
    frame_c.rssi = RssiDbm(-45);
    frame_b.rssi = RssiDbm(-51);
    registry.record_accepted(&gw_a, &frame_c, dec.clone(), 10_000);
    registry.record_accepted(&gw_a, &frame_b, dec.clone(), 11_000);

    let empty_macs = HashSet::new();
    let empty_keys = HashSet::new();
    let (cards, total, _, _) = registry.query_unique_page(UniquePageQuery {
        scope: &[],
        search: "",
        page: 1,
        per_page: 10,
        expanded_macs: &empty_macs,
        expanded_frames: &empty_keys,
        raw_open_keys: &empty_keys,
        now_ms: 11_500,
    });
    assert_eq!(total, 3);
    let macs: Vec<String> = cards.into_iter().map(|c| c.mac).collect();
    assert_eq!(
        macs,
        vec![
            "AA:00:00:00:00:01",
            "AA:00:00:00:00:02",
            "AA:00:00:00:00:03"
        ]
    );

    let opts = registry.list_mac_options(&[], "");
    let opt_macs: Vec<String> = opts.into_iter().map(|(m, _, _)| m).collect();
    assert_eq!(
        opt_macs,
        vec![
            "AA:00:00:00:00:01",
            "AA:00:00:00:00:02",
            "AA:00:00:00:00:03"
        ]
    );

    // Deterministic scanner ordering in RSSI series (alphabetical by gateway_key).
    registry.sample_rssi_tick(4, 12_000);
    let series = registry.build_rssi_series(frame_a.mac, 10, &[]);
    assert_eq!(series.curves.len(), 2);
    assert_eq!(series.curves[0].gateway_key, "ar/gw-dock-04");
    assert_eq!(series.curves[0].color_index, 0);
    assert_eq!(series.curves[1].gateway_key, "ar/gw-lobby-01");
    assert_eq!(series.curves[1].color_index, 1);

    let scoped_single = registry.build_rssi_series(frame_a.mac, 10, std::slice::from_ref(&gw_b));
    assert_eq!(scoped_single.curves.len(), 1);
    assert_eq!(scoped_single.curves[0].gateway_key, "ar/gw-dock-04");
    assert!(scoped_single.min_rssi.is_some());
    assert!(scoped_single.max_rssi.is_some());

    let scoped_multi = registry.build_rssi_series(frame_a.mac, 10, &[gw_a.clone(), gw_b.clone()]);
    assert_eq!(scoped_multi.curves.len(), 2);

    // Keep MAC_B alive at 200s; at t=312s (5m+ since A=1.5s and C=10s) only MAC_B remains.
    registry.record_accepted(&gw_a, &frame_b, dec, 200_000);
    let evicted = registry.evict_stale_beacons(312_000, 300_000);
    assert_eq!(evicted, 2);
    assert_eq!(registry.unique_count(&[]), 1);
    assert!(registry.contains_mac_in_scope(frame_b.mac, &[]));
    assert!(!registry.contains_mac_in_scope(frame_a.mac, &[]));
    assert!(!registry.contains_mac_in_scope(frame_c.mac, &[]));
}

#[test]
fn formats_fifo_stream_timestamp_with_full_date_and_ms() {
    let registry = BeaconRegistry::new(32);
    let prefix = TopicPrefix::parse("ar").expect("ar");
    let gw = GatewayKey::new(prefix, GatewayId::parse("864140a3").expect("gw"));
    let mut frame = frame_with_ad("0201061AFF4C000215FDA50693A4E24FB1AFCFC6EB0764782527114CB9C500");
    frame.timestamp = EpochSec(1_765_177_500);
    let dec = decode_ble_frame(&frame);
    registry.record_accepted(&gw, &frame, dec, 1_765_177_500_347);
    let fifo = registry.fifo_snapshot(&[], "", 10);
    assert_eq!(fifo.len(), 1);
    assert_eq!(fifo[0].time_label.len(), 23);
    assert!(fifo[0].time_label.ends_with(".347"));
}

#[test]
fn parses_reader_sample_payload_and_hb_and_routes_topics() {
    let sample: [u8; 34] = [
        203, 16, 2, 63, 163, 24, 51, 148, 65, 153, 168, 115, 12, 124, 26, 236, 3, 32, 2, 140, 177,
        197, 255, 71, 52, 99, 54, 55, 57, 101, 56, 109, 70, 215,
    ];
    let parsed = ReaderBeaconFrame::parse(&sample).expect("valid 34B reader frame");
    assert_eq!(parsed.reader_code.as_str(), "4c679e");
    assert_eq!(parsed.major, 800);
    assert_eq!(parsed.minor, 652);
    assert_eq!(parsed.rssi, -79);

    assert_eq!(
        ReaderBeaconFrame::parse(&sample[..33]),
        Err(ReaderDecodeError::PayloadTooShort(33))
    );
    let mut bad_code = sample;
    bad_code[24..30].copy_from_slice(b"      ");
    assert_eq!(
        ReaderBeaconFrame::parse(&bad_code),
        Err(ReaderDecodeError::InvalidReaderCode)
    );

    assert_eq!(
        parse_reader_hb_code(b"  4C679E\r\n").expect("hb").as_str(),
        "4c679e"
    );

    let prefixes = vec![TopicPrefix::parse("ar").expect("ar")];
    let policy = ReaderTopicPolicy {
        enabled: true,
        data_filters: vec!["rdr/+".to_owned()],
        hb_topic: "CRHC3048".to_owned(),
    };
    assert_eq!(
        demux_mqtt_topic_with_reader("rdr/wrong_topic_code", &prefixes, &policy),
        Some(DemuxedTopic::ReaderData)
    );
    assert_eq!(
        demux_mqtt_topic_with_reader("CRHC3048", &prefixes, &policy),
        Some(DemuxedTopic::ReaderHeartbeat)
    );
    assert!(demux_mqtt_topic_with_reader("rdr/a/b", &prefixes, &policy).is_none());
    assert!(demux_mqtt_topic_with_reader("other/CRHC3048", &prefixes, &policy).is_none());

    let subs = build_subscriptions(&prefixes, &policy);
    assert!(subs.contains(&String::from("rdr/+")));
    assert!(subs.contains(&String::from("CRHC3048")));

    let rules = ReaderFilterRules {
        rssi_min: -80,
        majors: vec![800],
        minors: vec![652],
    };
    assert!(rules.evaluate(&parsed).is_ok());

    let strict_rssi = ReaderFilterRules {
        rssi_min: -70,
        ..Default::default()
    };
    assert_eq!(
        strict_rssi.evaluate(&parsed),
        Err(DropReason::RssiThreshold)
    );

    let registry = ReaderBeaconRegistry::new(64);
    registry.record_accepted(&parsed, 1_765_177_500_123);
    let mut second_reader = parsed.clone();
    second_reader.reader_code = "aa1122".into();
    second_reader.rssi = -64;
    registry.record_accepted(&second_reader, 1_765_177_501_200);

    let expanded = HashSet::new();
    let (cards, total, _, _) = registry.query_unique_page(ReaderUniqueQuery {
        scope: None,
        search: "800:652",
        page: 1,
        per_page: 10,
        expanded_keys: &expanded,
        now_ms: 1_765_177_502_000,
    });
    assert_eq!(total, 1);
    assert_eq!(cards[0].major, 800);
    assert_eq!(cards[0].minor, 652);
    assert_eq!(cards[0].strongest_reader, "aa1122");
    assert_eq!(cards[0].extra_readers, 1);

    registry.sample_rssi_tick(4, 1_765_177_502_500);
    let series = registry.build_rssi_series(
        ReaderBeaconKey {
            major: 800,
            minor: 652,
        },
        10,
        None,
        true,
    );
    assert_eq!(series.curves.len(), 2);

    let mut ring = CircularRingBuffer::new(4);
    ring.push(CompactRssi::from_option(Some(-65)));
    ring.push(CompactRssi::from_option(None));
    ring.push(CompactRssi::from_option(Some(-79)));
    let pts = expand_rssi_ring(&ring, 10_000, 250);
    assert_eq!(pts.len(), 3);
    assert_eq!((pts[0].ts_ms, pts[0].rssi), (9_500, Some(-65)));
    assert_eq!((pts[1].ts_ms, pts[1].rssi), (9_750, None));
    assert_eq!((pts[2].ts_ms, pts[2].rssi), (10_000, Some(-79)));
}

#[test]
fn decodes_all_minew_beaconplus_v005_frames() {
    let fake_ibc = decode_ble_frame(&frame_with_ad(
        "0201060303F1FF17160112233445566778899AABBCCDDEEFF003E807D0C564",
    ));
    assert_eq!(fake_ibc.protocol, ProtocolKind::MinewExt);
    assert_eq!(
        find_field(&fake_ibc, "uuid"),
        Some("01122334-4556-6778-899A-ABBCCDDEEFF0")
    );
    assert_eq!(find_field(&fake_ibc, "major"), Some("1000"));
    assert_eq!(find_field(&fake_ibc, "minor"), Some("2000"));
    assert_eq!(find_field(&fake_ibc, "ranging"), Some("-59 dBm"));
    assert_eq!(find_field(&fake_ibc, "battery"), Some("100%"));

    let ht = decode_ble_frame(&frame_with_ad(
        "0201060303E1FF1016E1FFA1016419734864009078563412",
    ));
    assert_eq!(ht.protocol, ProtocolKind::MinewHt);
    assert_eq!(find_field(&ht, "battery"), Some("100%"));
    assert_eq!(find_field(&ht, "temp"), Some("25.45 °C"));
    assert_eq!(find_field(&ht, "humidity"), Some("72.39%"));
    assert_eq!(find_field(&ht, "mac"), Some("12:34:56:78:90:00"));

    let temp = decode_ble_frame(&frame_with_ad(
        "0201060303E1FF0E16E1FFA113641973009078563412",
    ));
    assert_eq!(temp.protocol, ProtocolKind::MinewTemp);
    assert_eq!(find_field(&temp, "temp"), Some("25.45 °C"));
    assert_eq!(find_field(&temp, "mac"), Some("12:34:56:78:90:00"));

    let acc = decode_ble_frame(&frame_with_ad(
        "0201060303E1FF1216E1FFA103640000FF80013B009078563412",
    ));
    assert_eq!(acc.protocol, ProtocolKind::MinewAcc);
    assert_eq!(find_field(&acc, "accel"), Some("X:0.00 Y:-0.50 Z:1.23g"));
    assert_eq!(find_field(&acc, "mac"), Some("12:34:56:78:90:00"));

    let lux = decode_ble_frame(&frame_with_ad(
        "0201060303E1FF0E16E1FFA105644000009078563412",
    ));
    assert_eq!(lux.protocol, ProtocolKind::MinewLux);
    assert_eq!(find_field(&lux, "lux"), Some("16384 lux"));

    let pressure = decode_ble_frame(&frame_with_ad(
        "0201060303E1FF0E16E1FFA110644000009078563412",
    ));
    assert_eq!(pressure.protocol, ProtocolKind::MinewPressure);
    assert_eq!(find_field(&pressure, "pressure"), Some("16384 gram"));

    let pir = decode_ble_frame(&frame_with_ad(
        "0201060303E1FF0E16E1FFA111640001009078563412",
    ));
    assert_eq!(pir.protocol, ProtocolKind::MinewPir);
    assert!(!pir.alarm_triggered);
    assert_eq!(find_field(&pir, "pir"), Some("Detected"));

    let pir_clear = decode_ble_frame(&frame_with_ad(
        "0201060303E1FF0E16E1FFA111640000009078563412",
    ));
    assert_eq!(find_field(&pir_clear, "pir"), Some("Clear"));

    let tvoc = decode_ble_frame(&frame_with_ad(
        "0201060303E1FF0E16E1FFA112644000009078563412",
    ));
    assert_eq!(tvoc.protocol, ProtocolKind::MinewTvoc);
    assert_eq!(find_field(&tvoc, "tvoc"), Some("16384 ppb"));

    let dfu = decode_ble_frame(&frame_with_ad("0201060303E1FF0B16E1FFA107009078563412"));
    assert_eq!(dfu.protocol, ProtocolKind::MinewDfu);
    assert_eq!(find_field(&dfu, "mode"), Some("DFU"));
    assert_eq!(find_field(&dfu, "mac"), Some("12:34:56:78:90:00"));

    let dev_info = decode_ble_frame(&frame_with_ad(
        "0201060303E1FF1016E1FFA10864009078563412594C574C",
    ));
    assert_eq!(dev_info.protocol, ProtocolKind::MinewDeviceInfo);
    assert_eq!(find_field(&dev_info, "name"), Some("YLWL"));
    assert_eq!(find_field(&dev_info, "battery"), Some("100%"));
    assert_eq!(find_field(&dev_info, "mac"), Some("12:34:56:78:90:00"));

    let cfg = decode_ble_frame(&frame_with_ad(
        "0201060303AAFE11079ECADC240EE5A9E093F304820100287F",
    ));
    assert_eq!(cfg.protocol, ProtocolKind::MinewConfig);
    assert_eq!(
        find_field(&cfg, "uuid"),
        Some("7F280001-8204-F393-E0A9-E50E24DCCA9E")
    );

    let acc_gyro = decode_ble_frame(&frame_with_ad(
        "0201060303E1FF1716E1FFA1150000FF80013B000000449E58009078563412",
    ));
    assert_eq!(acc_gyro.protocol, ProtocolKind::MinewAccGyro);
    assert_eq!(
        find_field(&acc_gyro, "accel"),
        Some("X:0.00 Y:-0.50 Z:1.23g")
    );
    assert_eq!(
        find_field(&acc_gyro, "gyro"),
        Some("X:0.00 Y:0.68 Z:-250.00 dps")
    );
    assert_eq!(find_field(&acc_gyro, "mac"), Some("12:34:56:78:90:00"));

    let dig_press = decode_ble_frame(&frame_with_ad(
        "0201060303E1FF1016E1FFA1176404840000009078563412",
    ));
    assert_eq!(dig_press.protocol, ProtocolKind::MinewDigitalPressure);
    assert_eq!(find_field(&dig_press, "pressure"), Some("1156.0 hPa"));

    let mag = decode_ble_frame(&frame_with_ad(
        "0201060303E1FF1216E1FFA1166400003380013B009078563412",
    ));
    assert_eq!(mag.protocol, ProtocolKind::MinewMagnetometer);
    assert_eq!(
        find_field(&mag, "mag"),
        Some("X:0.00 Y:51.50 Z:1.23 (10mG)")
    );

    let vib = decode_ble_frame(&frame_with_ad(
        "0201060303E1FF1116E1FFA118641234567801009078563412",
    ));
    assert_eq!(vib.protocol, ProtocolKind::MinewVibration);
    assert!(!vib.alarm_triggered);
    assert_eq!(find_field(&vib, "status"), Some("In Vibration"));
    assert_eq!(find_field(&vib, "timestamp"), Some("0x12345678"));

    let photo = decode_ble_frame(&frame_with_ad(
        "0201060303E1FF0E16E1FFA1196403E8009078563412",
    ));
    assert_eq!(photo.protocol, ProtocolKind::MinewPhotoresistance);
    assert_eq!(find_field(&photo, "lumens"), Some("1000 lm"));

    let tamper = decode_ble_frame(&frame_with_ad("0201060303E1FF0D16E1FFA1206401009078563412"));
    assert_eq!(tamper.protocol, ProtocolKind::MinewTamper);
    assert_eq!(tamper.vendor_class, "minew");
    assert_eq!(ProtocolKind::Ibeacon.vendor_class(), "apple");
    assert_eq!(ProtocolKind::EddyUid.vendor_class(), "eddy");
    assert_eq!(ProtocolKind::MokoAlarm.vendor_class(), "moko");
    assert_eq!(ProtocolKind::Raw.vendor_class(), "raw");
    assert!(!tamper.alarm_triggered);
    assert_eq!(find_field(&tamper, "status"), Some("Demolished"));

    let truncated_a1 = decode_ble_frame(&frame_with_ad("0201060516E1FFA101"));
    assert_eq!(truncated_a1.protocol, ProtocolKind::Raw);

    let fdf7_raw_bytes: [u8; 44] = hex::decode(
        "6B2752B44ECF7C83187F00B41D0201061916F7FD01164AA943F04740FF9CB0C7ECF8C0347000000000030000",
    )
    .expect("valid fdf7 frame")
    .try_into()
    .expect("44 bytes");
    let fdf7_frame = MqttBleFrame44::parse_single(&fdf7_raw_bytes).expect("parse fdf7");
    let fdf7_decoded = decode_ble_frame(&fdf7_frame);
    assert_eq!(fdf7_decoded.protocol, ProtocolKind::Raw);

    let valid_fake_ibc_bytes: [u8; 44] = hex::decode(
        "6B275394C30000AB70D700C81F0201060303F1FF1716CB10023FA31833944199A8730C7C1AEC032004FDC564",
    )
    .expect("valid fake ibeacon frame")
    .try_into()
    .expect("44 bytes");
    let valid_fake_ibc_frame =
        MqttBleFrame44::parse_single(&valid_fake_ibc_bytes).expect("parse fake ibc");
    let valid_fake_ibc = decode_ble_frame(&valid_fake_ibc_frame);
    assert_eq!(valid_fake_ibc.protocol, ProtocolKind::MinewExt);
    assert_eq!(
        find_field(&valid_fake_ibc, "uuid"),
        Some("CB10023F-A318-3394-4199-A8730C7C1AEC")
    );
    assert_eq!(find_field(&valid_fake_ibc, "major"), Some("800"));
    assert_eq!(find_field(&valid_fake_ibc, "minor"), Some("1277"));
    assert_eq!(find_field(&valid_fake_ibc, "ranging"), Some("-59 dBm"));
    assert_eq!(find_field(&valid_fake_ibc, "battery"), Some("100%"));
}

#[test]
fn deduplicates_unique_ibeacons_and_ignores_non_ibeacons() {
    let registry = BeaconRegistry::new(64);
    let gw_a = GatewayKey::new(
        TopicPrefix::parse("ar").expect("ar"),
        GatewayId::parse("gw-01").expect("gw-01"),
    );
    let gw_b = GatewayKey::new(
        TopicPrefix::parse("ar").expect("ar"),
        GatewayId::parse("gw-02").expect("gw-02"),
    );

    let fake_ibc_raw: [u8; 44] = hex::decode(
        "6B275394C30000AB70D700C81F0201060303F1FF1716CB10023FA31833944199A8730C7C1AEC032004FDC564",
    )
    .expect("hex")
    .try_into()
    .expect("44b");
    let fake_ibc_frame = MqttBleFrame44::parse_single(&fake_ibc_raw).expect("parse");
    registry.record_accepted(
        &gw_a,
        &fake_ibc_frame,
        decode_ble_frame(&fake_ibc_frame),
        1_000,
    );

    let mut apple_same_ids =
        frame_with_ad("0201061AFF4C000215CB10023FA31833944199A8730C7C1AEC032004FDC5");
    apple_same_ids.mac = MacAddress([0xC3, 0x00, 0x00, 0xAB, 0x70, 0xD7]);
    apple_same_ids.rssi = RssiDbm(-52);
    registry.record_accepted(
        &gw_b,
        &apple_same_ids,
        decode_ble_frame(&apple_same_ids),
        1_500,
    );

    let mut second_ibc =
        frame_with_ad("0201061AFF4C000215FDA50693A4E24FB1AFCFC6EB0764782527114CB9C5");
    second_ibc.mac = MacAddress([0xAA, 0x11, 0x22, 0x33, 0x44, 0x01]);
    registry.record_accepted(&gw_a, &second_ibc, decode_ble_frame(&second_ibc), 1_600);

    let mut same_maj_min_other_mac = fake_ibc_frame;
    same_maj_min_other_mac.mac = MacAddress([0xC3, 0x00, 0x00, 0xAB, 0x70, 0xDF]);
    same_maj_min_other_mac.rssi = RssiDbm(-67);
    registry.record_accepted(
        &gw_a,
        &same_maj_min_other_mac,
        decode_ble_frame(&same_maj_min_other_mac),
        1_650,
    );

    let fdf7_raw: [u8; 44] = hex::decode(
        "6B2752B44ECF7C83187F00B41D0201061916F7FD01164AA943F04740FF9CB0C7ECF8C0347000000000030000",
    )
    .expect("hex")
    .try_into()
    .expect("44b");
    let fdf7_frame = MqttBleFrame44::parse_single(&fdf7_raw).expect("parse");
    registry.record_accepted(&gw_a, &fdf7_frame, decode_ble_frame(&fdf7_frame), 1_700);

    let ht_frame = frame_with_ad("0201060303E1FF1016E1FFA1016419734864009078563412");
    registry.record_accepted(&gw_a, &ht_frame, decode_ble_frame(&ht_frame), 1_800);

    let mut expanded = HashSet::new();
    expanded.insert("C3:00:00:AB:70:D7".into());
    let raw_open = HashSet::new();

    let (cards, total, page, total_pages) =
        registry.query_unique_ibeacon_page(UniqueIbeaconPageQuery {
            scope: &[],
            search: "",
            page: 1,
            per_page: 10,
            expanded_keys: &expanded,
            raw_open_keys: &raw_open,
            now_ms: 2_000,
        });
    assert_eq!((total, page, total_pages), (3, 1, 1));
    assert_eq!(cards[0].mac, "C3:00:00:AB:70:D7");
    assert_eq!(cards[0].major, 800);
    assert_eq!(cards[0].minor, 1277);
    assert_eq!(cards[0].battery, "100%");
    assert_eq!(cards[0].ranging, "-59 dBm");
    assert_eq!(cards[0].extra_scanners, 1);
    assert!(cards[0].card_open);
    assert_eq!(cards[0].sightings.len(), 2);

    let (filtered, f_total, _, _) = registry.query_unique_ibeacon_page(UniqueIbeaconPageQuery {
        scope: &[],
        search: "800:1277",
        page: 1,
        per_page: 10,
        expanded_keys: &expanded,
        raw_open_keys: &raw_open,
        now_ms: 2_000,
    });
    assert_eq!(f_total, 2);
    assert_eq!(filtered[0].mac, "C3:00:00:AB:70:D7");
    assert_eq!(filtered[1].mac, "C3:00:00:AB:70:DF");

    let (_, gw_b_total, _, _) = registry.query_unique_ibeacon_page(UniqueIbeaconPageQuery {
        scope: std::slice::from_ref(&gw_b),
        search: "",
        page: 1,
        per_page: 10,
        expanded_keys: &expanded,
        raw_open_keys: &raw_open,
        now_ms: 2_000,
    });
    assert_eq!(gw_b_total, 1);
}

#[test]
fn caps_per_beacon_sightings_to_top_16_gateways() {
    use app::telemetry::registry::MAX_GATEWAYS_PER_BEACON;
    let registry = BeaconRegistry::new(64);
    let mac = MacAddress([0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0x42]);
    let mut frame = frame_with_ad("0201061AFF4C000215FDA50693A4E24FB1AFCFC6EB0764782527114CB9C5");
    frame.mac = mac;

    for i in 0..25u8 {
        let gw = GatewayKey::new(
            TopicPrefix::parse("ar").unwrap(),
            GatewayId::parse(&format!("gw-{i:02}")).unwrap(),
        );
        frame.rssi = RssiDbm(-95 + (i as i8));
        registry.record_accepted(&gw, &frame, decode_ble_frame(&frame), 10_000);
    }

    let snapshot = registry.export_snapshot(&[]);
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].by_gateway.len(), MAX_GATEWAYS_PER_BEACON);
    assert_eq!(snapshot[0].best_active_rssi, -71);
    assert!(!snapshot[0].by_gateway.contains_key(&GatewayKey::new(
        TopicPrefix::parse("ar").unwrap(),
        GatewayId::parse("gw-00").unwrap(),
    )));
    assert!(snapshot[0].by_gateway.contains_key(&GatewayKey::new(
        TopicPrefix::parse("ar").unwrap(),
        GatewayId::parse("gw-24").unwrap(),
    )));
}

#[test]
fn counts_low_battery_beacons_up_to_50_percent_and_preserves_multislot_battery() {
    use app::telemetry::ble_decoder::parse_battery_pct;

    assert_eq!(parse_battery_pct("50%"), Some(50));
    assert_eq!(parse_battery_pct("51%"), Some(51));
    assert_eq!(parse_battery_pct("0%"), Some(0));
    assert_eq!(parse_battery_pct("100%"), Some(100));
    assert_eq!(parse_battery_pct("255%"), None);
    assert_eq!(parse_battery_pct("2600 mV (50%)"), Some(50));
    assert_eq!(parse_battery_pct("2500 mV"), Some(38));
    assert_eq!(parse_battery_pct("3000 mV"), Some(100));
    assert_eq!(parse_battery_pct("-"), None);

    let gw_a = GatewayKey::new(
        TopicPrefix::parse("ar").unwrap(),
        GatewayId::parse("gw-a").unwrap(),
    );
    let gw_b = GatewayKey::new(
        TopicPrefix::parse("ar").unwrap(),
        GatewayId::parse("gw-b").unwrap(),
    );
    let registry = BeaconRegistry::new(64);

    let mut minew_50 =
        frame_with_ad("0201060303F1FF1716CB10023FA31833944199A8730C7C1AEC032004FDC532");
    minew_50.mac = MacAddress([0xAA, 0x00, 0x00, 0x00, 0x00, 0x01]);
    registry.record_accepted(&gw_a, &minew_50, decode_ble_frame(&minew_50), 1_000);

    let mut apple_same_mac =
        frame_with_ad("0201061AFF4C000215FDA50693A4E24FB1AFCFC6EB0764782527114CB9C5");
    apple_same_mac.mac = MacAddress([0xAA, 0x00, 0x00, 0x00, 0x00, 0x01]);
    registry.record_accepted(
        &gw_a,
        &apple_same_mac,
        decode_ble_frame(&apple_same_mac),
        1_200,
    );

    let mut minew_100 =
        frame_with_ad("0201060303F1FF1716CB10023FA31833944199A8730C7C1AEC032004FDC564");
    minew_100.mac = MacAddress([0xAA, 0x00, 0x00, 0x00, 0x00, 0x02]);
    registry.record_accepted(&gw_a, &minew_100, decode_ble_frame(&minew_100), 1_300);
    registry.record_accepted(&gw_b, &minew_100, decode_ble_frame(&minew_100), 1_350);

    let mut ht_20 = frame_with_ad("0201060303E1FF1016E1FFA1011419734864009078563412");
    ht_20.mac = MacAddress([0xAA, 0x00, 0x00, 0x00, 0x00, 0x03]);
    registry.record_accepted(&gw_b, &ht_20, decode_ble_frame(&ht_20), 1_400);

    let mut apple_only =
        frame_with_ad("0201061AFF4C000215FDA50693A4E24FB1AFCFC6EB0764782527114CB9C5");
    apple_only.mac = MacAddress([0xAA, 0x00, 0x00, 0x00, 0x00, 0x04]);
    registry.record_accepted(&gw_a, &apple_only, decode_ble_frame(&apple_only), 1_500);

    let mut eddy_2500 = frame_with_ad("0201060303AAFE1116AAFE200009C41900000000010000000A");
    eddy_2500.mac = MacAddress([0xAA, 0x00, 0x00, 0x00, 0x00, 0x05]);
    registry.record_accepted(&gw_a, &eddy_2500, decode_ble_frame(&eddy_2500), 1_600);

    let all_batt = registry.battery_summary(&[], 50);
    assert_eq!(all_batt.reported_count, 4);
    assert_eq!(all_batt.low_count, 3);
    assert_eq!(all_batt.critical_count, 1);
    assert_eq!(all_batt.tone(), "tone-bad");

    let gw_a_batt = registry.battery_summary(std::slice::from_ref(&gw_a), 50);
    assert_eq!(gw_a_batt.reported_count, 3);
    assert_eq!(gw_a_batt.low_count, 2);
    assert_eq!(gw_a_batt.critical_count, 0);
    assert_eq!(gw_a_batt.tone(), "tone-warn");

    let gw_b_batt = registry.battery_summary(std::slice::from_ref(&gw_b), 50);
    assert_eq!(gw_b_batt.reported_count, 2);
    assert_eq!(gw_b_batt.low_count, 1);
    assert_eq!(gw_b_batt.critical_count, 1);
    assert_eq!(gw_b_batt.tone(), "tone-bad");

    let rdr_reg = ReaderBeaconRegistry::new(64);
    rdr_reg.record_accepted(
        &ReaderBeaconFrame {
            reader_code: "rdr001".into(),
            major: 100,
            minor: 1,
            rssi: -85,
        },
        2_000,
    );
    rdr_reg.record_accepted(
        &ReaderBeaconFrame {
            reader_code: "rdr002".into(),
            major: 100,
            minor: 2,
            rssi: -86,
        },
        2_000,
    );
    rdr_reg.record_accepted(
        &ReaderBeaconFrame {
            reader_code: "rdr001".into(),
            major: 100,
            minor: 3,
            rssi: -84,
        },
        2_000,
    );
    assert_eq!(rdr_reg.weak_signal_count(None, -85), 2);
    assert_eq!(rdr_reg.weak_signal_count(Some("rdr001"), -85), 1);
    assert_eq!(rdr_reg.weak_signal_count(Some("rdr002"), -85), 1);
}

#[test]
fn excludes_silent_gateways_and_readers_from_rssi_series_windows() {
    let gw_active = GatewayKey::new(
        TopicPrefix::parse("ar").unwrap(),
        GatewayId::parse("gw-active").unwrap(),
    );
    let gw_silent = GatewayKey::new(
        TopicPrefix::parse("ar").unwrap(),
        GatewayId::parse("gw-silent").unwrap(),
    );
    let mac = MacAddress([0xAA, 0xBB, 0xCC, 0x00, 0x11, 0x22]);
    let mut frame = frame_with_ad("0201061AFF4C000215FDA50693A4E24FB1AFCFC6EB0764782527114CB9C5");
    frame.mac = mac;

    let reg = BeaconRegistry::new(64);
    frame.rssi = RssiDbm(-72);
    reg.record_accepted(&gw_active, &frame, decode_ble_frame(&frame), 1_000);
    frame.rssi = RssiDbm(-60);
    reg.record_accepted(&gw_silent, &frame, decode_ble_frame(&frame), 1_000);

    let rdr_reg = ReaderBeaconRegistry::new(64);
    let rdr_key = ReaderBeaconKey {
        major: 800,
        minor: 1297,
    };
    rdr_reg.record_accepted(
        &ReaderBeaconFrame {
            reader_code: "1e43f4".into(),
            major: rdr_key.major,
            minor: rdr_key.minor,
            rssi: -72,
        },
        1_000,
    );
    rdr_reg.record_accepted(
        &ReaderBeaconFrame {
            reader_code: "4c679e".into(),
            major: rdr_key.major,
            minor: rdr_key.minor,
            rssi: -60,
        },
        1_000,
    );

    for tick in 1..=60u64 {
        let now_ms = 1_000 + tick * 250;
        frame.rssi = RssiDbm(-72);
        reg.record_accepted(&gw_active, &frame, decode_ble_frame(&frame), now_ms);
        rdr_reg.record_accepted(
            &ReaderBeaconFrame {
                reader_code: "1e43f4".into(),
                major: rdr_key.major,
                minor: rdr_key.minor,
                rssi: -72,
            },
            now_ms,
        );
        reg.sample_rssi_tick(tick, now_ms);
        rdr_reg.sample_rssi_tick(tick, now_ms);
    }

    let gw_10s = reg.build_rssi_series(mac, 10, &[]);
    assert_eq!(gw_10s.curves.len(), 1);
    assert_eq!(gw_10s.curves[0].gateway_key, "ar/gw-active");
    assert_eq!(gw_10s.curves[0].color_index, 0);
    assert_eq!(reg.build_rssi_series(mac, 60, &[]).curves.len(), 2);

    let rdr_10s = rdr_reg.build_rssi_series(rdr_key, 10, None, true);
    assert_eq!(rdr_10s.curves.len(), 1);
    assert_eq!(rdr_10s.curves[0].gateway_key, "1e43f4");
    assert_eq!(rdr_10s.curves[0].color_index, 0);
    assert_eq!(
        rdr_reg
            .build_rssi_series(rdr_key, 60, None, true)
            .curves
            .len(),
        2
    );

    for tick in 61..=280u64 {
        let now_ms = 1_000 + tick * 250;
        frame.rssi = RssiDbm(-72);
        reg.record_accepted(&gw_active, &frame, decode_ble_frame(&frame), now_ms);
        rdr_reg.record_accepted(
            &ReaderBeaconFrame {
                reader_code: "1e43f4".into(),
                major: rdr_key.major,
                minor: rdr_key.minor,
                rssi: -72,
            },
            now_ms,
        );
        reg.sample_rssi_tick(tick, now_ms);
        rdr_reg.sample_rssi_tick(tick, now_ms);
    }

    let gw_60s = reg.build_rssi_series(mac, 60, &[]);
    assert_eq!(gw_60s.curves.len(), 1);
    assert_eq!(gw_60s.curves[0].gateway_key, "ar/gw-active");
    assert_eq!(gw_60s.curves[0].color_index, 0);

    let rdr_60s = rdr_reg.build_rssi_series(rdr_key, 60, None, true);
    assert_eq!(rdr_60s.curves.len(), 1);
    assert_eq!(rdr_60s.curves[0].gateway_key, "1e43f4");
    assert_eq!(rdr_60s.curves[0].color_index, 0);

    let rdr_60s_single = rdr_reg.build_rssi_series(rdr_key, 60, None, false);
    assert_eq!(rdr_60s_single.curves.len(), 1);
    assert_eq!(rdr_60s_single.curves[0].gateway_key, "1e43f4");
}

#[test]
fn records_full_raw_mqtt_samples_only_for_pinned_beacon_with_refcount_and_window() {
    let gw_a = GatewayKey::new(
        TopicPrefix::parse("ar").unwrap(),
        GatewayId::parse("gw-a").unwrap(),
    );
    let gw_b = GatewayKey::new(
        TopicPrefix::parse("ar").unwrap(),
        GatewayId::parse("gw-b").unwrap(),
    );
    let mac = MacAddress([0xAA, 0xBB, 0xCC, 0x11, 0x22, 0x33]);
    let mut frame = frame_with_ad("0201061AFF4C000215FDA50693A4E24FB1AFCFC6EB0764782527114CB9C5");
    frame.mac = mac;

    let reg = BeaconRegistry::new(64);
    reg.record_accepted(&gw_a, &frame, decode_ble_frame(&frame), 1_000);
    assert!(reg.snapshot_raw_rssi(mac, 60, &[], 1_000).is_empty());

    reg.pin_raw_rssi(mac);
    reg.pin_raw_rssi(mac);

    let rdr_reg = ReaderBeaconRegistry::new(64);
    let rdr_key = ReaderBeaconKey {
        major: 800,
        minor: 652,
    };
    rdr_reg.record_accepted(
        &ReaderBeaconFrame {
            reader_code: "1e43f4".into(),
            major: rdr_key.major,
            minor: rdr_key.minor,
            rssi: -70,
        },
        1_000,
    );
    assert!(
        rdr_reg
            .snapshot_raw_rssi(rdr_key, 60, None, true, 1_000)
            .is_empty()
    );
    rdr_reg.pin_raw_rssi(rdr_key);

    for i in 0..5u64 {
        let ts = 10_000 + i * 150;
        let gw = if i % 2 == 0 { &gw_a } else { &gw_b };
        let rssi = -60 - (i as i8);
        frame.rssi = RssiDbm(rssi);
        reg.record_accepted(gw, &frame, decode_ble_frame(&frame), ts);

        let rdr = if i % 2 == 0 { "1e43f4" } else { "4c679e" };
        rdr_reg.record_accepted(
            &ReaderBeaconFrame {
                reader_code: rdr.into(),
                major: rdr_key.major,
                minor: rdr_key.minor,
                rssi,
            },
            ts,
        );
    }

    let gw_all = reg.snapshot_raw_rssi(mac, 60, &[], 12_000);
    assert_eq!(gw_all.len(), 5);
    assert_eq!(
        gw_all.iter().map(|s| s.rssi).collect::<Vec<_>>(),
        vec![-60, -61, -62, -63, -64]
    );
    assert_eq!(
        reg.snapshot_raw_rssi(mac, 60, std::slice::from_ref(&gw_a), 12_000)
            .len(),
        3
    );

    let rdr_all = rdr_reg.snapshot_raw_rssi(rdr_key, 60, None, true, 12_000);
    assert_eq!(rdr_all.len(), 5);
    assert_eq!(
        rdr_reg
            .snapshot_raw_rssi(rdr_key, 60, Some("4c679e"), false, 12_000)
            .len(),
        2
    );
    assert!(
        !rdr_reg
            .snapshot_raw_rssi(rdr_key, 60, None, false, 12_000)
            .is_empty()
    );

    assert!(reg.snapshot_raw_rssi(mac, 10, &[], 22_000).is_empty());
    assert_eq!(reg.snapshot_raw_rssi(mac, 60, &[], 22_000).len(), 5);

    reg.unpin_raw_rssi(mac);
    assert_eq!(reg.snapshot_raw_rssi(mac, 60, &[], 22_000).len(), 5);

    frame.rssi = RssiDbm(-55);
    reg.record_accepted(&gw_a, &frame, decode_ble_frame(&frame), 75_000);
    let pruned = reg.snapshot_raw_rssi(mac, 60, &[], 75_000);
    assert_eq!(pruned.len(), 1);
    assert_eq!(pruned[0].rssi, -55);

    reg.unpin_raw_rssi(mac);
    assert!(reg.snapshot_raw_rssi(mac, 60, &[], 75_000).is_empty());

    rdr_reg.unpin_raw_rssi(rdr_key);
    assert!(
        rdr_reg
            .snapshot_raw_rssi(rdr_key, 60, None, true, 12_000)
            .is_empty()
    );
}

#[test]
fn evaluates_1hz_sliding_window_proximity_with_adjustable_params() {
    use app::telemetry::proximity::{ProximityConfig, SecBucket, evaluate_proximity_series};

    let mut near_buckets = Vec::new();
    let mut far_buckets = Vec::new();
    for s in 0..60usize {
        if s % 6 == 4 {
            near_buckets.push(SecBucket { sum: -80, cnt: 1 });
            far_buckets.push(SecBucket { sum: -75, cnt: 1 });
        } else {
            near_buckets.push(SecBucket { sum: -150, cnt: 2 });
            far_buckets.push(SecBucket { sum: -162, cnt: 2 });
        }
    }

    let stable = evaluate_proximity_series(
        "800:635".into(),
        vec![
            ("4c65ea".into(), near_buckets.clone(), 60_000),
            ("4c679e".into(), far_buckets.clone(), 60_000),
        ],
        ProximityConfig::default(),
    );
    assert_eq!(stable.current_winner.as_deref(), Some("4c65ea"));
    assert_eq!(stable.switches_60s, 0);
    assert_eq!(stable.config.window_sec, 5);
    assert!(stable.runner_up_delta.unwrap_or(0.0) > 2.0);

    let twitchy = evaluate_proximity_series(
        "800:635".into(),
        vec![
            ("4c65ea".into(), near_buckets, 60_000),
            ("4c679e".into(), far_buckets, 60_000),
        ],
        ProximityConfig {
            window_sec: 1,
            hysteresis_db: 0.0,
            confirm_sec: 1,
            fast_switch_db: 8.0,
            stale_after_sec: 2,
            stale_penalty_db: 3.0,
        },
    );
    assert!(twitchy.switches_60s >= 10);

    let mut move_a = Vec::new();
    let mut move_b = Vec::new();
    for s in 0..16usize {
        if s < 10 {
            move_a.push(SecBucket { sum: -68, cnt: 1 });
            move_b.push(SecBucket { sum: -78, cnt: 1 });
        } else {
            move_a.push(SecBucket { sum: -78, cnt: 1 });
            move_b.push(SecBucket { sum: -70, cnt: 1 });
        }
    }
    let moved = evaluate_proximity_series(
        "800:900".into(),
        vec![
            ("nodeA".into(), move_a, 16_000),
            ("nodeB".into(), move_b, 16_000),
        ],
        ProximityConfig {
            window_sec: 3,
            hysteresis_db: 2.5,
            confirm_sec: 2,
            fast_switch_db: 12.0,
            stale_after_sec: 2,
            stale_penalty_db: 3.0,
        },
    );
    assert_eq!(moved.current_winner.as_deref(), Some("nodeB"));
    assert_eq!(moved.switches_60s, 1);

    let mut fast_a = vec![SecBucket { sum: -70, cnt: 1 }; 10];
    let mut fast_b = vec![SecBucket { sum: -80, cnt: 1 }; 10];
    fast_a.push(SecBucket { sum: -88, cnt: 1 });
    fast_b.push(SecBucket { sum: -62, cnt: 1 });
    let fast = evaluate_proximity_series(
        "800:901".into(),
        vec![
            ("nodeA".into(), fast_a, 11_000),
            ("nodeB".into(), fast_b, 11_000),
        ],
        ProximityConfig {
            window_sec: 1,
            hysteresis_db: 2.5,
            confirm_sec: 5,
            fast_switch_db: 8.0,
            stale_after_sec: 2,
            stale_penalty_db: 3.0,
        },
    );
    assert_eq!(fast.current_winner.as_deref(), Some("nodeB"));
    assert_eq!(fast.switches_60s, 1);
    assert!(fast.winners.last().is_some_and(|w| w.switched));
}

#[test]
fn ranks_top5_strongest_rssi_on_chart_while_preserving_all_readers_in_table() {
    use app::telemetry::proximity::ProximityConfig;

    let rdr_reg = ReaderBeaconRegistry::new(64);
    let key = ReaderBeaconKey {
        major: 800,
        minor: 777,
    };

    for tick in 1..=20u64 {
        let now_ms = 1_000 + tick * 250;
        for i in 1..=5u8 {
            let code = format!("rdr-{i:02}");
            let rssi = -83 + (i as i8) * 2;
            for _ in 0..3 {
                rdr_reg.record_accepted(
                    &ReaderBeaconFrame {
                        reader_code: code.as_str().into(),
                        major: key.major,
                        minor: key.minor,
                        rssi,
                    },
                    now_ms,
                );
            }
        }
        for i in 6..=8u8 {
            let code = format!("rdr-{i:02}");
            let rssi = if i == 8 { -58 } else { -70 + (i as i8) };
            rdr_reg.record_accepted(
                &ReaderBeaconFrame {
                    reader_code: code.as_str().into(),
                    major: key.major,
                    minor: key.minor,
                    rssi,
                },
                now_ms,
            );
        }
        rdr_reg.sample_rssi_tick(tick, now_ms);
    }

    let prox = rdr_reg.build_proximity_series(key, None, true, ProximityConfig::default());
    assert_eq!(prox.current_winner.as_deref(), Some("rdr-08"));
    assert_eq!(prox.curves.len(), 5);
    assert!(prox.curves.iter().any(|c| c.node_id == "rdr-08"));
    assert_eq!(prox.nodes.len(), 8);
    assert_eq!(prox.nodes[0].node_id, "rdr-08");
    assert!(prox.nodes[0].is_winner);
    assert!(prox.nodes[0].color_index.is_some());
    assert_eq!(
        prox.nodes
            .iter()
            .filter(|n| n.color_index.is_some())
            .count(),
        5
    );
    assert!(prox.nodes[5..8].iter().all(|n| n.color_index.is_none()));

    let rssi_60 = rdr_reg.build_rssi_series(key, 60, None, true);
    assert_eq!(rssi_60.curves.len(), 5);
    assert!(rssi_60.curves.iter().any(|c| c.gateway_key == "rdr-08"));
}
