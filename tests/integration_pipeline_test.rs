use app::app::TelemetryRuntime;
use app::config::AppConfig;
use app::models::{User, UserRole};
use app::security::cmd_signer::{GatewayCommandKind, build_signed_command_json};
use app::telemetry::filter_engine::ActiveFilterRules;
use app::telemetry::frame44::MqttBleFrame44;
use app::telemetry::gateway_fleet::{GatewayFleet, current_epoch_ms};
use app::telemetry::registry::BeaconRegistry;
use app::telemetry::types::{EpochSec, GatewayId, GatewayKey, MacAddress, RssiDbm, TopicPrefix};
use app::telemetry::workers::{CommandAckRegistry, RawMqttPacket, process_raw_packet};
use bytes::Bytes;
use laravel::model::create;
use laravel::testing::prelude::*;
use parking_lot::RwLock;
use rumqttc::{AsyncClient, Event, Incoming, MqttOptions, QoS, Transport};
use rustls_pemfile::{certs, private_key};
use std::io::BufReader;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;

fn test_app_config() -> AppConfig {
    let mut cfg = AppConfig::load_from_env().expect("env loaded");
    cfg.mqtt_enabled = false;
    cfg.mqtt_topic_prefixes = vec![
        TopicPrefix::parse("ar").expect("ar"),
        TopicPrefix::parse("sg").expect("sg"),
    ];
    cfg.telemetry_max_unique_devices = 64;
    cfg.telemetry_gateway_rate_limit_pps = 50_000;
    cfg
}

fn build_frame44(mac: [u8; 6], rssi: i8, ad_hex: &str, epoch: u32) -> [u8; 44] {
    let raw = hex::decode(ad_hex).expect("hex");
    let mut ad = [0u8; 31];
    let len = raw.len().min(31);
    ad[..len].copy_from_slice(&raw[..len]);
    MqttBleFrame44 {
        timestamp: EpochSec(epoch),
        mac: MacAddress(mac),
        pdu_type: 0,
        rssi: RssiDbm(rssi),
        payload_len: len as u8,
        ad_payload: ad,
    }
    .to_bytes()
}

#[tokio::test]
async fn stress_10k_packets_per_sec_multi_gateway_attribution() {
    let runtime = TelemetryRuntime::build(test_app_config()).expect("runtime built");
    let now_ms = current_epoch_ms();
    let epoch = (now_ms / 1000) as u32;

    let gateways = [
        ("ar", "gw-01", -52i8),
        ("ar", "gw-02", -66i8),
        ("ar", "gw-03", -74i8),
        ("sg", "gw-04", -49i8),
        ("sg", "gw-05", -71i8),
        ("sg", "gw-06", -81i8),
    ];

    let ibc_hex = "0201061AFF4C000215FDA50693A4E24FB1AFCFC6EB0764782527114CB9C500";
    let start = std::time::Instant::now();

    for batch_idx in 0..20 {
        for (gw_idx, (pfx, id, base_rssi)) in gateways.iter().enumerate() {
            let mut batch = Vec::with_capacity(100 * 44);
            for frame_i in 0..100u8 {
                let (mac, ad_hex) = if frame_i == 0 {
                    ([0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0x01], ibc_hex)
                } else {
                    (
                        [
                            0xAA,
                            0xBB,
                            0xCC,
                            (gw_idx as u8) + 1,
                            (batch_idx % 4) as u8,
                            frame_i,
                        ],
                        "02010603FFCAFE",
                    )
                };
                let frame = build_frame44(mac, *base_rssi, ad_hex, epoch);
                batch.extend_from_slice(&frame);
            }
            runtime.worker_pool.dispatch(RawMqttPacket {
                topic: format!("{pfx}/data/{id}"),
                payload: Bytes::from(batch),
                received_ms: now_ms,
            });
        }
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while runtime.registry.total_accepted() < 12_000 {
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let elapsed = start.elapsed();
    let accepted = runtime.registry.total_accepted();
    assert_eq!(
        accepted, 12_000,
        "all 12,000 burst frames processed in {elapsed:?}"
    );
    assert_eq!(runtime.fleet.count_total(), 6);
    assert!(
        runtime.registry.unique_count(&[]) <= 64,
        "tiered LRU cap enforced"
    );

    runtime
        .aggregator
        .tick_1hz(&runtime.fleet, &runtime.registry, now_ms + 1000);

    let shared_mac = MacAddress([0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0x01]);
    let series = runtime.registry.build_rssi_series(shared_mac, 60, &[]);
    assert!(
        series.curves.len() >= 2,
        "multi-scanner RSSI overlay tracks multiple gateways"
    );
}

#[tokio::test]
async fn mqtts_tls_handshake_and_signed_command_ack() {
    let _ = tokio_rustls::rustls::crypto::aws_lc_rs::default_provider().install_default();
    let cert =
        rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned(), "localhost".to_owned()])
            .expect("self-signed cert");
    let cert_pem = cert.cert.pem();
    let key_pem = cert.key_pair.serialize_pem();

    let cert_chain = certs(&mut BufReader::new(cert_pem.as_bytes()))
        .collect::<Result<Vec<_>, _>>()
        .expect("cert chain");
    let key = private_key(&mut BufReader::new(key_pem.as_bytes()))
        .expect("key")
        .expect("key present");

    let tls_cfg = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(cert_chain, key)
        .expect("tls server config");
    let acceptor = TlsAcceptor::from(Arc::new(tls_cfg));

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let ibc_bytes = build_frame44(
        [0x11, 0x22, 0x33, 0x44, 0x55, 0x66],
        -58,
        "0201061AFF4C000215FDA50693A4E24FB1AFCFC6EB0764782527114CB9C500",
        (current_epoch_ms() / 1000) as u32,
    );

    tokio::spawn(async move {
        let Ok((tcp, _)) = listener.accept().await else {
            return;
        };
        let Ok(mut stream) = acceptor.accept(tcp).await else {
            return;
        };
        let mut buf = [0u8; 1024];
        let _ = stream.read(&mut buf).await;
        // CONNACK
        let _ = stream.write_all(&[0x20, 0x02, 0x00, 0x00]).await;
        let _ = stream.read(&mut buf).await;
        // SUBACK (msg id 1, qos 1)
        let _ = stream.write_all(&[0x90, 0x03, 0x00, 0x01, 0x01]).await;
        // PUBLISH to ar/data/gw01 (44B frame)
        let topic = b"ar/data/gw01";
        let rem = 2 + topic.len() + ibc_bytes.len();
        let mut pkt = vec![0x30, rem as u8, 0x00, topic.len() as u8];
        pkt.extend_from_slice(topic);
        pkt.extend_from_slice(&ibc_bytes);
        let _ = stream.write_all(&pkt).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    });

    let mut opts = MqttOptions::new("test_tls_client", "127.0.0.1", addr.port());
    opts.set_keep_alive(Duration::from_secs(10));
    opts.set_transport(Transport::tls(cert_pem.into_bytes(), None, None));

    let (client, mut eventloop) = AsyncClient::new(opts, 16);
    client
        .subscribe("ar/data/+", QoS::AtLeastOnce)
        .await
        .expect("subscribe");

    let (sync_tx, _sync_rx) = mpsc::channel(16);
    let fleet = GatewayFleet::new(32, 1000, sync_tx);
    let registry = BeaconRegistry::new(64);
    let prefixes = RwLock::new(vec![TopicPrefix::parse("ar").unwrap()]);
    let filters = RwLock::new(ActiveFilterRules::default());
    let acks = CommandAckRegistry::default();

    let mut received_publish = false;
    for _ in 0..8 {
        if let Ok(Event::Incoming(Incoming::Publish(p))) =
            tokio::time::timeout(Duration::from_secs(2), eventloop.poll())
                .await
                .expect("poll timeout")
        {
            process_raw_packet(
                RawMqttPacket {
                    topic: p.topic,
                    payload: p.payload,
                    received_ms: current_epoch_ms(),
                },
                &prefixes,
                &fleet,
                &registry,
                &filters,
                &acks,
            );
            received_publish = true;
            break;
        }
    }
    assert!(received_publish, "MQTTS TLS publish received");
    assert_eq!(registry.total_accepted(), 1);

    let key = GatewayKey::new(
        TopicPrefix::parse("ar").unwrap(),
        GatewayId::parse("gw01").unwrap(),
    );
    let rx = acks.register(key.clone(), 42);
    let signed_json = build_signed_command_json("admin", "cubeacon", GatewayCommandKind::Ping, 42);
    assert!(signed_json.contains("\"auth\":\""));
    acks.resolve(
        &key,
        br#"{"res":"pong","code":0,"cmd":"ping","seq":42,"timestamp":1765000001}"#,
    );
    let ack = rx.await.expect("command ack resolved");
    assert_eq!(ack.res, "pong");
    assert_eq!(ack.code, 0);
}

#[laravel::test]
async fn http_auth_rbac_cswsh_and_csv_sanitization(app: Application) -> laravel::Result<()> {
    app.command("migrate --force").await.assert_successful();
    app.get("/").await.assert_redirect_to("/login");

    let admin = create!(User {
        name: "Admin Ops",
        email: "ops-admin@cubeacon.local",
        password: "AdminSecret#123",
        role: UserRole::Admin,
    })
    .await?;

    let login_resp = app
        .post("/login")
        .header("Host", "analytics.iotaru.my.id")
        .form(json!({
            "email": "ops-admin@cubeacon.local",
            "password": "AdminSecret#123"
        }))
        .await;
    login_resp.assert_redirect().assert_header("location", "/");

    let engineer = create!(User {
        name: "Field Eng",
        email: "field-eng@cubeacon.local",
        password: "EngSecret#123",
        role: UserRole::Engineer,
    })
    .await?;

    let dash = app.get("/").acting_as(&admin).await;
    dash.assert_ok()
        .assert_dont_see("Start Test")
        .assert_dont_see("Stop Test");

    app.get("/brokers").acting_as(&admin).await.assert_ok();
    app.get("/audit").acting_as(&admin).await.assert_ok();

    app.get("/brokers")
        .acting_as(&engineer)
        .await
        .assert_forbidden();
    app.post("/gateways/ar/gw01/command")
        .acting_as(&engineer)
        .json(json!({ "cmd": "reboot" }))
        .await
        .assert_forbidden();

    app.post("/gateways/ar/gw01/command")
        .acting_as(&engineer)
        .json(json!({ "cmd": "ping" }))
        .await
        .assert_status(503);

    // CSWSH Origin check on WebSocket endpoint (rejects before upgrade negotiation)
    app.get("/ws/telemetry")
        .acting_as(&admin)
        .header("Origin", "https://evil.attacker.test")
        .header("Host", "127.0.0.1:8000")
        .await
        .assert_forbidden();

    app.get("/ws/telemetry")
        .acting_as(&admin)
        .header("Origin", "https://evil.attacker.test")
        .header("Host", "127.0.0.1:8000")
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
        .await
        .assert_forbidden();

    // CSV formula neutralization on exported beacons
    let runtime = app.resolve::<Arc<TelemetryRuntime>>().await;
    let payload_ad = "02010611093D434D447C27202F432063616C63272141";
    let frame = build_frame44(
        [0xDE, 0xAD, 0xBE, 0xEF, 0x00, 0x01],
        -55,
        payload_ad,
        (current_epoch_ms() / 1000) as u32,
    );
    let parsed = MqttBleFrame44::parse_single(&frame).expect("frame");
    let decoded = app::telemetry::ble_decoder::decode_ble_frame(&parsed);
    let key = GatewayKey::new(
        TopicPrefix::parse("ar").unwrap(),
        GatewayId::parse("gw01").unwrap(),
    );
    runtime
        .fleet
        .ensure_gateway(&key.prefix, &key.device_id, current_epoch_ms());
    runtime.registry.pin_raw_rssi(parsed.mac);
    runtime
        .registry
        .record_accepted(&key, &parsed, decoded, current_epoch_ms());
    runtime.registry.record_accepted(
        &key,
        &parsed,
        app::telemetry::ble_decoder::decode_ble_frame(&parsed),
        current_epoch_ms(),
    );

    let csv_resp = app.get("/export/beacons.csv").acting_as(&admin).await;
    csv_resp.assert_ok();
    csv_resp.assert_see("'=CMD");

    runtime.registry.sample_rssi_tick(4, current_epoch_ms());
    let rssi_xlsx = app
        .get("/export/rssi.xlsx?scope=ar/gw01&window=60")
        .acting_as(&admin)
        .await;
    rssi_xlsx.assert_ok();
    rssi_xlsx.assert_download("cubeacon-rssi-chart.xlsx");
    assert!(
        rssi_xlsx.text().as_bytes().starts_with(&[0x50, 0x4B]),
        "expected /export/rssi.xlsx to start with PK ZIP header"
    );

    // /reader route, CSWSH check, worker dispatch from rdr/+ & CRHC3048, and CSV export
    app.get("/reader").acting_as(&admin).await.assert_ok();
    app.get("/reader").acting_as(&engineer).await.assert_ok();

    app.get("/ws/reader-telemetry")
        .acting_as(&admin)
        .header("Origin", "https://evil.attacker.test")
        .header("Host", "127.0.0.1:8000")
        .await
        .assert_forbidden();

    runtime.worker_pool.dispatch(RawMqttPacket {
        topic: String::from("CRHC3048"),
        payload: Bytes::from_static(b"4C679E"),
        received_ms: current_epoch_ms(),
    });
    runtime
        .reader
        .registry
        .pin_raw_rssi(app::telemetry::reader::registry::ReaderBeaconKey {
            major: 800,
            minor: 652,
        });
    let rdr_sample: [u8; 34] = [
        203, 16, 2, 63, 163, 24, 51, 148, 65, 153, 168, 115, 12, 124, 26, 236, 3, 32, 2, 140, 177,
        197, 255, 71, 52, 99, 54, 55, 57, 101, 56, 109, 70, 215,
    ];
    runtime.worker_pool.dispatch(RawMqttPacket {
        topic: String::from("rdr/wrong_topic_id"),
        payload: Bytes::copy_from_slice(&rdr_sample),
        received_ms: current_epoch_ms(),
    });

    let deadline_rdr = tokio::time::Instant::now() + Duration::from_secs(3);
    while runtime.reader.registry.total_accepted() < 1 {
        if tokio::time::Instant::now() >= deadline_rdr {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(runtime.reader.registry.total_accepted(), 1);
    assert!(
        runtime
            .reader
            .fleet
            .get_summary("4c679e", current_epoch_ms())
            .is_some()
    );

    let rdr_csv = app
        .get("/reader/export/beacons.csv")
        .acting_as(&admin)
        .await;
    rdr_csv.assert_ok();
    rdr_csv.assert_see("4c679e,1,800,652,-79,");

    let rdr_xlsx = app
        .get("/reader/export/beacons.xlsx?mac=800:652&window=60")
        .acting_as(&admin)
        .await;
    rdr_xlsx.assert_ok();

    runtime
        .reader
        .registry
        .sample_rssi_tick(4, current_epoch_ms());
    let rdr_rssi_xlsx = app
        .get("/reader/export/rssi.xlsx?mac=800:652&window=10&overlay=true")
        .acting_as(&admin)
        .await;
    rdr_rssi_xlsx.assert_ok();
    rdr_rssi_xlsx.assert_download("cubeacon-reader-rssi-chart.xlsx");
    assert!(
        rdr_rssi_xlsx.text().as_bytes().starts_with(&[0x50, 0x4B]),
        "expected /reader/export/rssi.xlsx to start with PK ZIP header"
    );

    app.post("/reader/filters/apply")
        .acting_as(&admin)
        .json(json!({ "rssi_min": -70, "majors": "800", "minors": "" }))
        .await
        .assert_ok();

    app.post("/reader/filters/reset")
        .acting_as(&admin)
        .json(json!({}))
        .await
        .assert_ok();

    Ok(())
}

#[tokio::test]
async fn mqtt_on_demand_connects_on_first_client_and_disconnects_after_idle() {
    use app::config::MqttScheme;
    use app::telemetry::broadcaster::TelemetryBroadcaster;
    use app::telemetry::mqtt_client::BrokerRuntimeConfig;
    use app::telemetry::supervisor::MqttSupervisor;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let listener = TcpListener::bind("127.0.0.1:1883")
        .await
        .expect("bind mock mqtt");
    let port = listener.local_addr().expect("addr").port();
    let connect_count = Arc::new(AtomicUsize::new(0));
    let cnt_srv = Arc::clone(&connect_count);

    let srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let cnt_conn = Arc::clone(&cnt_srv);
            tokio::spawn(async move {
                let mut buf = [0u8; 256];
                if let Ok(n) = sock.read(&mut buf).await
                    && n > 0
                {
                    cnt_conn.fetch_add(1, Ordering::AcqRel);
                    let _ = sock.write_all(&[0x20, 0x02, 0x00, 0x00]).await;
                    let mut sink = [0u8; 256];
                    while let Ok(r) = sock.read(&mut sink).await {
                        if r == 0 {
                            break;
                        }
                        if (sink[0] >> 4) == 8 && r >= 4 {
                            let _ = sock.write_all(&[0x90, 0x03, sink[2], sink[3], 0x00]).await;
                        } else if (sink[0] >> 4) == 12 {
                            let _ = sock.write_all(&[0xd0, 0x00]).await;
                        } else if (sink[0] >> 4) == 14 {
                            break;
                        }
                    }
                }
            });
        }
    });

    let runtime = TelemetryRuntime::build(test_app_config()).expect("runtime");
    let supervisor = MqttSupervisor::new(
        Arc::clone(&runtime.worker_pool),
        Arc::clone(&runtime.allowed_prefixes),
        Arc::clone(&runtime.aggregator),
        true,
        Duration::from_millis(800),
    );
    supervisor.start();
    let broadcaster = TelemetryBroadcaster::new(150, 500, 5, Arc::clone(&supervisor));

    let broker_cfg = BrokerRuntimeConfig {
        broker_id: 1,
        name: String::from("Mock"),
        scheme: MqttScheme::Mqtt,
        host: String::from("127.0.0.1"),
        port,
        prefixes: vec![TopicPrefix::parse("ar").expect("ar")],
        username: None,
        password: None,
        tls_verify: false,
        ca_cert_pem: None,
        client_cert_pem: None,
        client_key_pem: None,
        keepalive_sec: 30,
        clean_session: true,
        client_id_prefix: String::from("cb_test"),
        max_packet_bytes: 16_384,
        qos: 1,
        reconnect_min_ms: 500,
        reconnect_max_ms: 2000,
        allow_localhost: true,
        reader_policy: runtime.config.reader_topic_policy(),
    };

    supervisor.activate(Some(broker_cfg)).await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(supervisor.is_idle_standby());
    assert_eq!(runtime.aggregator.broker_label(), "Idle (No Web Clients)");
    assert_eq!(connect_count.load(Ordering::Acquire), 0);

    assert!(broadcaster.try_acquire_slot(1));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while connect_count.load(Ordering::Acquire) < 1 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!supervisor.is_idle_standby());
    assert_eq!(
        connect_count.load(Ordering::Acquire),
        1,
        "broker_label={}",
        runtime.aggregator.broker_label()
    );

    broadcaster.release_slot(1);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(broadcaster.try_acquire_slot(1));
    tokio::time::sleep(Duration::from_millis(750)).await;
    assert!(!supervisor.is_idle_standby());
    assert_eq!(connect_count.load(Ordering::Acquire), 1);

    broadcaster.release_slot(1);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(supervisor.is_idle_standby());
    assert_eq!(runtime.aggregator.broker_label(), "Idle (No Web Clients)");

    srv.abort();
}
