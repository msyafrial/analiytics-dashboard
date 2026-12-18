#![forbid(unsafe_code)]

use app::security::cmd_signer::{GatewayCommandKind, sign_gateway_command};
use app::telemetry::frame44::MqttBleFrame44;
use app::telemetry::types::{EpochSec, MacAddress, RssiDbm};
use rumqttc::{AsyncClient, MqttOptions, QoS, Transport};
use rustls_pemfile::{certs, private_key};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::BufReader;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, broadcast};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;

#[derive(Clone)]
struct SimConfig {
    serve_addr: Option<String>,
    serve_tls_addr: Option<String>,
    tls_cert: Option<String>,
    tls_key: Option<String>,
    connect_url: Option<String>,
    pps: u64,
    admin_user: String,
    admin_pass: String,
}

#[derive(Clone, Debug)]
struct BrokerPublish {
    topic: String,
    payload: Vec<u8>,
}

#[derive(Clone)]
struct VirtualGateway {
    prefix: &'static str,
    device_id: &'static str,
    model: &'static str,
    mode: &'static str,
    ip_wlan: &'static str,
    ip_eth: &'static str,
    rssi_bias: i8,
    seen_seqs: Arc<Mutex<VecDeque<u32>>>,
}

#[derive(Deserialize)]
struct IncomingCmd {
    cmd: String,
    seq: u32,
    auth: String,
}

#[derive(Serialize)]
struct AckPayload<'a> {
    res: &'a str,
    code: u8,
    cmd: &'a str,
    seq: u32,
    timestamp: u64,
}

fn build_virtual_gateways() -> Vec<VirtualGateway> {
    vec![
        VirtualGateway {
            prefix: "ar",
            device_id: "gw-lobby-01",
            model: "Cubeacon-GW-S3",
            mode: "ethernet",
            ip_wlan: "0.0.0.0",
            ip_eth: "10.12.1.11",
            rssi_bias: 4,
            seen_seqs: Arc::new(Mutex::new(VecDeque::with_capacity(10))),
        },
        VirtualGateway {
            prefix: "ar",
            device_id: "gw-warehouse-02",
            model: "Cubeacon-GW-S3",
            mode: "ethernet",
            ip_wlan: "0.0.0.0",
            ip_eth: "10.12.1.12",
            rssi_bias: -2,
            seen_seqs: Arc::new(Mutex::new(VecDeque::with_capacity(10))),
        },
        VirtualGateway {
            prefix: "ar",
            device_id: "gw-coldroom-03",
            model: "Cubeacon-GW-S3",
            mode: "wifi",
            ip_wlan: "10.12.4.23",
            ip_eth: "0.0.0.0",
            rssi_bias: -6,
            seen_seqs: Arc::new(Mutex::new(VecDeque::with_capacity(10))),
        },
        VirtualGateway {
            prefix: "ar",
            device_id: "gw-dock-04",
            model: "Cubeacon-GW-Pro",
            mode: "ethernet",
            ip_wlan: "0.0.0.0",
            ip_eth: "10.12.1.14",
            rssi_bias: -10,
            seen_seqs: Arc::new(Mutex::new(VecDeque::with_capacity(10))),
        },
        VirtualGateway {
            prefix: "sg",
            device_id: "gw-changi-01",
            model: "Cubeacon-GW-S3",
            mode: "ethernet",
            ip_wlan: "0.0.0.0",
            ip_eth: "172.16.20.11",
            rssi_bias: 2,
            seen_seqs: Arc::new(Mutex::new(VecDeque::with_capacity(10))),
        },
        VirtualGateway {
            prefix: "sg",
            device_id: "gw-jurong-02",
            model: "Cubeacon-GW-Pro",
            mode: "wifi",
            ip_wlan: "172.16.24.19",
            ip_eth: "0.0.0.0",
            rssi_bias: -4,
            seen_seqs: Arc::new(Mutex::new(VecDeque::with_capacity(10))),
        },
    ]
}

#[tokio::main]
async fn main() {
    let _ = tokio_rustls::rustls::crypto::aws_lc_rs::default_provider().install_default();
    let cfg = parse_cli_args();
    let gateways = Arc::new(build_virtual_gateways());

    if let Some(connect_url) = cfg.connect_url.clone() {
        run_client_publisher(connect_url, cfg.pps, gateways).await;
        return;
    }

    let serve_addr = cfg
        .serve_addr
        .clone()
        .unwrap_or_else(|| String::from("127.0.0.1:1883"));

    let (pub_tx, _) = broadcast::channel::<BrokerPublish>(4096);
    let retained = Arc::new(Mutex::new(HashMap::<String, Vec<u8>>::new()));

    for gw in gateways.iter() {
        let topic = format!("{}/info/{}/status", gw.prefix, gw.device_id);
        let payload = status_json_bytes(gw);
        retained.lock().await.insert(topic, payload);
    }

    if let Some(tls_addr) = cfg.serve_tls_addr.clone() {
        let cert_path = cfg.tls_cert.clone().unwrap_or_default();
        let key_path = cfg.tls_key.clone().unwrap_or_default();
        let pub_c = pub_tx.clone();
        let ret_c = Arc::clone(&retained);
        let gw_c = Arc::clone(&gateways);
        let cfg_c = cfg.clone();
        tokio::spawn(async move {
            run_tls_broker(&tls_addr, &cert_path, &key_path, pub_c, ret_c, gw_c, cfg_c).await;
        });
    }

    spawn_simulator_feed(
        cfg.pps,
        pub_tx.clone(),
        Arc::clone(&retained),
        Arc::clone(&gateways),
    );
    run_plain_broker(&serve_addr, pub_tx, retained, gateways, cfg).await;
}

fn parse_cli_args() -> SimConfig {
    let args: Vec<String> = std::env::args().collect();
    let mut cfg = SimConfig {
        serve_addr: None,
        serve_tls_addr: None,
        tls_cert: None,
        tls_key: None,
        connect_url: None,
        pps: 240,
        admin_user: String::from("admin"),
        admin_pass: String::from("cubeacon"),
    };
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--serve-broker" if i + 1 < args.len() => {
                cfg.serve_addr = Some(args[i + 1].clone());
                i += 2;
            }
            "--serve-tls-broker" if i + 1 < args.len() => {
                cfg.serve_tls_addr = Some(args[i + 1].clone());
                i += 2;
            }
            "--cert" if i + 1 < args.len() => {
                cfg.tls_cert = Some(args[i + 1].clone());
                i += 2;
            }
            "--key" if i + 1 < args.len() => {
                cfg.tls_key = Some(args[i + 1].clone());
                i += 2;
            }
            "--connect" if i + 1 < args.len() => {
                cfg.connect_url = Some(args[i + 1].clone());
                i += 2;
            }
            "--pps" if i + 1 < args.len() => {
                cfg.pps = args[i + 1].parse().unwrap_or(240).max(6);
                i += 2;
            }
            "--admin-user" if i + 1 < args.len() => {
                cfg.admin_user = args[i + 1].clone();
                i += 2;
            }
            "--admin-pass" if i + 1 < args.len() => {
                cfg.admin_pass = args[i + 1].clone();
                i += 2;
            }
            _ => i += 1,
        }
    }
    if cfg.serve_addr.is_none() && cfg.connect_url.is_none() && cfg.serve_tls_addr.is_none() {
        cfg.serve_addr = Some(String::from("127.0.0.1:1883"));
    }
    cfg
}

async fn run_plain_broker(
    addr: &str,
    pub_tx: broadcast::Sender<BrokerPublish>,
    retained: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    gateways: Arc<Vec<VirtualGateway>>,
    cfg: SimConfig,
) {
    let listener = TcpListener::bind(addr).await.expect("bind tcp mqtt broker");
    println!(
        "[ble_simulator] plain MQTT broker listening on {addr} ({} pkt/s)",
        cfg.pps
    );
    loop {
        let Ok((stream, peer)) = listener.accept().await else {
            continue;
        };
        let pub_c = pub_tx.clone();
        let ret_c = Arc::clone(&retained);
        let gw_c = Arc::clone(&gateways);
        let cfg_c = cfg.clone();
        tokio::spawn(async move {
            handle_mqtt_client(stream, peer, pub_c, ret_c, gw_c, cfg_c).await;
        });
    }
}

async fn run_tls_broker(
    addr: &str,
    cert_path: &str,
    key_path: &str,
    pub_tx: broadcast::Sender<BrokerPublish>,
    retained: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    gateways: Arc<Vec<VirtualGateway>>,
    cfg: SimConfig,
) {
    let cert_file = File::open(cert_path).expect("open tls cert");
    let key_file = File::open(key_path).expect("open tls key");
    let cert_chain: Vec<_> = certs(&mut BufReader::new(cert_file))
        .filter_map(Result::ok)
        .collect();
    let key = private_key(&mut BufReader::new(key_file))
        .expect("read private key")
        .expect("missing private key");

    let tls_cfg = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(cert_chain, key)
        .expect("valid tls config");
    let acceptor = TlsAcceptor::from(Arc::new(tls_cfg));
    let listener = TcpListener::bind(addr).await.expect("bind tls mqtt broker");
    println!("[ble_simulator] MQTTS broker listening on {addr}");

    loop {
        let Ok((tcp, peer)) = listener.accept().await else {
            continue;
        };
        let acc = acceptor.clone();
        let pub_c = pub_tx.clone();
        let ret_c = Arc::clone(&retained);
        let gw_c = Arc::clone(&gateways);
        let cfg_c = cfg.clone();
        tokio::spawn(async move {
            if let Ok(tls) = acc.accept(tcp).await {
                handle_mqtt_client(tls, peer, pub_c, ret_c, gw_c, cfg_c).await;
            }
        });
    }
}

async fn handle_mqtt_client<S>(
    mut stream: S,
    _peer: SocketAddr,
    pub_tx: broadcast::Sender<BrokerPublish>,
    retained: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    gateways: Arc<Vec<VirtualGateway>>,
    cfg: SimConfig,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let mut rx = pub_tx.subscribe();
    let mut subscriptions: Vec<String> = Vec::new();
    let mut next_pid: u16 = 1;

    loop {
        tokio::select! {
            pkt = read_mqtt_packet(&mut stream) => {
                let Some((header, body)) = pkt else {
                    break;
                };
                let ptype = header >> 4;
                match ptype {
                    1 => {
                        let _ = stream.write_all(&[0x20, 0x02, 0x00, 0x00]).await;
                    }
                    3 => {
                        let qos = (header >> 1) & 0x03;
                        if body.len() >= 2 {
                            let tlen = u16::from_be_bytes([body[0], body[1]]) as usize;
                            let after_topic = 2 + tlen;
                            if body.len() >= after_topic {
                                let topic = String::from_utf8_lossy(&body[2..after_topic]).to_string();
                                let mut payload_start = after_topic;
                                if qos > 0 && body.len() >= after_topic + 2 {
                                    let pid_hi = body[after_topic];
                                    let pid_lo = body[after_topic + 1];
                                    payload_start += 2;
                                    if qos == 1 {
                                        let _ = stream.write_all(&[0x40, 0x02, pid_hi, pid_lo]).await;
                                    }
                                }
                                let payload = &body[payload_start..];
                                handle_incoming_cmd(&topic, payload, &gateways, &cfg, &pub_tx).await;
                            }
                        }
                    }
                    8 => {
                        if body.len() >= 2 {
                            let mut pos = 2usize;
                            let mut granted = Vec::new();
                            while pos + 2 <= body.len() {
                                let flen = u16::from_be_bytes([body[pos], body[pos + 1]]) as usize;
                                pos += 2;
                                if pos + flen + 1 > body.len() {
                                    break;
                                }
                                let filter = String::from_utf8_lossy(&body[pos..pos + flen]).to_string();
                                pos += flen;
                                let req_qos = body[pos].min(1);
                                pos += 1;
                                subscriptions.push(filter.clone());
                                granted.push(req_qos);
                            }
                            let mut suback = vec![0x90, (2 + granted.len()) as u8, body[0], body[1]];
                            suback.extend_from_slice(&granted);
                            if stream.write_all(&suback).await.is_err() {
                                break;
                            }
                            let snap = retained.lock().await.clone();
                            for (topic, payload) in snap {
                                if topic_matches_any(&topic, &subscriptions) {
                                    let wire = encode_publish(&topic, &payload, next_pid);
                                    next_pid = next_pid.wrapping_add(1).max(1);
                                    if stream.write_all(&wire).await.is_err() {
                                        return;
                                    }
                                }
                            }
                        }
                    }
                    10 => {
                        if body.len() >= 2 {
                            let _ = stream.write_all(&[0xB0, 0x02, body[0], body[1]]).await;
                        }
                    }
                    12 => {
                        let _ = stream.write_all(&[0xD0, 0x00]).await;
                    }
                    14 => break,
                    _ => {}
                }
            }
            Ok(msg) = rx.recv() => {
                if topic_matches_any(&msg.topic, &subscriptions) {
                    let wire = encode_publish(&msg.topic, &msg.payload, next_pid);
                    next_pid = next_pid.wrapping_add(1).max(1);
                    if stream.write_all(&wire).await.is_err() {
                        break;
                    }
                }
            }
        }
    }
}

async fn handle_incoming_cmd(
    topic: &str,
    payload: &[u8],
    gateways: &[VirtualGateway],
    cfg: &SimConfig,
    pub_tx: &broadcast::Sender<BrokerPublish>,
) {
    let parts: Vec<&str> = topic.split('/').collect();
    if parts.len() != 3 || parts[1] != "cmd" {
        return;
    }
    let Some(gw) = gateways
        .iter()
        .find(|g| g.prefix == parts[0] && g.device_id == parts[2])
    else {
        return;
    };
    let Ok(cmd) = serde_json::from_slice::<IncomingCmd>(payload) else {
        return;
    };

    let kind = match cmd.cmd.as_str() {
        "ping" => GatewayCommandKind::Ping,
        "identify" => GatewayCommandKind::Identify,
        "reboot" => GatewayCommandKind::Reboot,
        _ => return,
    };

    let expected = sign_gateway_command(&cfg.admin_user, &cfg.admin_pass, kind, cmd.seq);
    let auth_ok = expected.as_bytes().ct_eq(cmd.auth.as_bytes()).unwrap_u8() == 1;

    let mut code = 0u8;
    let mut res = "ok";
    if !auth_ok {
        res = "err";
        code = 2;
    } else {
        let mut fifo = gw.seen_seqs.lock().await;
        if fifo.contains(&cmd.seq) {
            res = "err";
            code = 3;
        } else {
            if fifo.len() >= 10 {
                fifo.pop_front();
            }
            fifo.push_back(cmd.seq);
        }
    }

    let ack = AckPayload {
        res,
        code,
        cmd: &cmd.cmd,
        seq: cmd.seq,
        timestamp: now_epoch_secs(),
    };
    let _ = pub_tx.send(BrokerPublish {
        topic: format!("{}/res/{}", gw.prefix, gw.device_id),
        payload: serde_json::to_vec(&ack).unwrap_or_default(),
    });
}

fn spawn_simulator_feed(
    pps: u64,
    pub_tx: broadcast::Sender<BrokerPublish>,
    retained: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    gateways: Arc<Vec<VirtualGateway>>,
) {
    let pub_hb = pub_tx.clone();
    let gw_hb = Arc::clone(&gateways);
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        loop {
            tick.tick().await;
            for gw in gw_hb.iter() {
                let status_topic = format!("{}/info/{}/status", gw.prefix, gw.device_id);
                let status_payload = status_json_bytes(gw);
                retained
                    .lock()
                    .await
                    .insert(status_topic.clone(), status_payload.clone());
                let _ = pub_hb.send(BrokerPublish {
                    topic: status_topic,
                    payload: status_payload,
                });
                let _ = pub_hb.send(BrokerPublish {
                    topic: format!("{}/hb", gw.prefix),
                    payload: gw.device_id.as_bytes().to_vec(),
                });
            }
        }
    });

    tokio::spawn(async move {
        let batch_ticks_per_sec = if pps >= 1000 { 20u64 } else { 10u64 };
        let interval_ms = 1000 / batch_ticks_per_sec;
        let frames_per_tick = (pps / batch_ticks_per_sec).max(1);
        let mut tick = tokio::time::interval(Duration::from_millis(interval_ms));
        let mut step: u64 = 0;

        loop {
            tick.tick().await;
            let now_ms = now_epoch_ms();
            let epoch = (now_ms / 1000) as u32;
            let gw_count = gateways.len() as u64;
            let per_gw = (frames_per_tick / gw_count).max(1);

            for (gw_idx, gw) in gateways.iter().enumerate() {
                let mut buf = Vec::with_capacity((per_gw as usize) * 44);
                for f in 0..per_gw {
                    let frame =
                        build_sim_frame(step.wrapping_add(f), gw_idx, gw.rssi_bias, epoch, now_ms);
                    buf.extend_from_slice(&frame);
                }
                let _ = pub_tx.send(BrokerPublish {
                    topic: format!("{}/data/{}", gw.prefix, gw.device_id),
                    payload: buf,
                });
                step = step.wrapping_add(per_gw);
            }
        }
    });
}

async fn run_client_publisher(url: String, pps: u64, gateways: Arc<Vec<VirtualGateway>>) {
    let trimmed = url.trim();
    let is_tls = trimmed.starts_with("mqtts://");
    let host_port = trimmed
        .strip_prefix("mqtts://")
        .or_else(|| trimmed.strip_prefix("mqtt://"))
        .unwrap_or(trimmed);
    let (host, port_str) = host_port.split_once(':').unwrap_or((host_port, "1883"));
    let port: u16 = port_str.parse().unwrap_or(if is_tls { 8883 } else { 1883 });

    let mut opts = MqttOptions::new("cubeacon_sim_pub", host, port);
    opts.set_keep_alive(Duration::from_secs(30));
    if is_tls {
        opts.set_transport(Transport::tls_with_default_config());
    }
    let (client, mut eventloop) = AsyncClient::new(opts, 512);
    tokio::spawn(async move {
        loop {
            let _ = eventloop.poll().await;
        }
    });

    let ticks_per_sec = 10u64;
    let per_gw = ((pps / ticks_per_sec) / gateways.len() as u64).max(1);
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let mut step: u64 = 0;

    loop {
        tick.tick().await;
        let now_ms = now_epoch_ms();
        let epoch = (now_ms / 1000) as u32;
        for (gw_idx, gw) in gateways.iter().enumerate() {
            if step.is_multiple_of(50) {
                let _ = client
                    .publish(
                        format!("{}/info/{}/status", gw.prefix, gw.device_id),
                        QoS::AtLeastOnce,
                        true,
                        status_json_bytes(gw),
                    )
                    .await;
                let _ = client
                    .publish(
                        format!("{}/hb", gw.prefix),
                        QoS::AtMostOnce,
                        false,
                        gw.device_id,
                    )
                    .await;
            }
            let mut buf = Vec::with_capacity((per_gw as usize) * 44);
            for f in 0..per_gw {
                buf.extend_from_slice(&build_sim_frame(
                    step + f,
                    gw_idx,
                    gw.rssi_bias,
                    epoch,
                    now_ms,
                ));
            }
            let _ = client
                .publish(
                    format!("{}/data/{}", gw.prefix, gw.device_id),
                    QoS::AtMostOnce,
                    false,
                    buf,
                )
                .await;
            step = step.wrapping_add(1);
        }
    }
}

fn build_sim_frame(step: u64, gw_idx: usize, rssi_bias: i8, epoch: u32, now_ms: u64) -> [u8; 44] {
    const VECTORS: &[(&str, [u8; 6], u8)] = &[
        (
            "0201061AFF4C000215FDA50693A4E24FB1AFCFC6EB0764782527114CB9C500",
            [0xAA, 0x11, 0x22, 0x33, 0x44, 0x01],
            0,
        ),
        (
            "0201061A16E1FFE2C56DB5DFFB48D2B060D0F5A71096E007D00064C2620000",
            [0xAA, 0x11, 0x22, 0x33, 0x44, 0x02],
            0,
        ),
        (
            "0201060D094D696E65775F426561636F6E",
            [0xAA, 0x11, 0x22, 0x33, 0x44, 0x03],
            4,
        ),
        (
            "0201060303AAFE1716AAFE00EEEDD1EBEAC04E5DEF0123A1B2C3D4E5F60000",
            [0xAA, 0x11, 0x22, 0x33, 0x44, 0x04],
            2,
        ),
        (
            "0201060303AAFE0F16AAFE10EA036375626561636F6E07",
            [0xAA, 0x11, 0x22, 0x33, 0x44, 0x05],
            2,
        ),
        (
            "0201060303AAFE1116AAFE20000C870D8000000E0800008C45000000000000",
            [0xAA, 0x11, 0x22, 0x33, 0x44, 0x06],
            2,
        ),
        (
            "0201060F16E0FE20020005C3000014ADF601000A094D4B20427574746F6E00",
            [0xC3, 0x00, 0x00, 0x14, 0xAD, 0xF6],
            0,
        ),
        (
            "181600EA0000000A0000000003E800FAC50BB8C3000014ADF6020A00",
            [0xDD, 0x12, 0xB6, 0xC5, 0xBA, 0x08],
            0,
        ),
        (
            "020106020A001216ABFE40000A0C4D0403DD12B6C5BA6D0020",
            [0xDD, 0x12, 0xB6, 0xC5, 0xBA, 0x6D],
            0,
        ),
        (
            "020A001A16ABFE50C50A000102030405060708090A0B0C0D0E0F0001000100",
            [0xDD, 0x12, 0xB6, 0xC5, 0xBA, 0x6D],
            0,
        ),
        (
            "020106020A001816ABFE60000A010001FEC0FEC0C3C00C4500DD12B6C5BA6D",
            [0xDD, 0x12, 0xB6, 0xC5, 0xBA, 0x6D],
            4,
        ),
        (
            "020106020A001316ABFE70000A00C801370C2B03D916E3A62095",
            [0xD9, 0x16, 0xE3, 0xA6, 0x20, 0x95],
            2,
        ),
        ("02010603FF1234", [0xFE, 0xED, 0xFA, 0xCE, 0x00, 0x13], 6),
    ];

    let idx = (step as usize) % VECTORS.len();
    let (ad_hex, mut mac, pdu) = VECTORS[idx];
    if step.is_multiple_of(19) {
        mac[5] = mac[5].wrapping_add(((step / 19) % 24) as u8);
    }

    let t = (now_ms as f64) / 1000.0;
    let mac_phase = f64::from(mac[5]) * 0.43;
    let gw_phase = (gw_idx as f64) * 1.15;
    let smooth_wave =
        (t * 0.65 + mac_phase + gw_phase).sin() * 4.5 + (t * 0.27 + gw_phase * 0.7).cos() * 2.0;
    let rssi = ((-62.0 + smooth_wave + f64::from(rssi_bias)) as i32).clamp(-99, -28) as i8;

    let bytes = hex::decode(ad_hex).unwrap_or_default();
    let mut ad = [0u8; 31];
    let len = bytes.len().min(31);
    ad[..len].copy_from_slice(&bytes[..len]);

    let is_ttl_probe = step.is_multiple_of(97);
    let is_len_probe = step.is_multiple_of(131);
    if is_ttl_probe || is_len_probe {
        mac = [0xFE, 0xED, 0xFA, 0xCE, 0x99, 0x99];
    }

    let frame = MqttBleFrame44 {
        timestamp: EpochSec(if is_ttl_probe { 1000 } else { epoch }),
        mac: MacAddress(mac),
        pdu_type: pdu,
        rssi: RssiDbm(rssi),
        payload_len: if is_len_probe { 45 } else { len as u8 },
        ad_payload: ad,
    };
    frame.to_bytes()
}

fn status_json_bytes(gw: &VirtualGateway) -> Vec<u8> {
    serde_json::json!({
        "status": "online",
        "device_id": gw.device_id,
        "model": gw.model,
        "mode": gw.mode,
        "ipwlan": gw.ip_wlan,
        "ipeth": gw.ip_eth,
        "firm_ver": "2.4.1",
        "ui_ver": "2.4.0",
        "dev_ver": "nRF52840-3.1"
    })
    .to_string()
    .into_bytes()
}

fn topic_matches_any(topic: &str, filters: &[String]) -> bool {
    filters.iter().any(|f| mqtt_topic_matches(f, topic))
}

fn mqtt_topic_matches(filter: &str, topic: &str) -> bool {
    let f_parts: Vec<&str> = filter.split('/').collect();
    let t_parts: Vec<&str> = topic.split('/').collect();
    for (i, fp) in f_parts.iter().enumerate() {
        if *fp == "#" {
            return true;
        }
        let Some(tp) = t_parts.get(i) else {
            return false;
        };
        if *fp != "+" && fp != tp {
            return false;
        }
    }
    f_parts.len() == t_parts.len()
}

fn encode_publish(topic: &str, payload: &[u8], _pid: u16) -> Vec<u8> {
    let tbytes = topic.as_bytes();
    let rem_len = 2 + tbytes.len() + payload.len();
    let mut out = Vec::with_capacity(5 + rem_len);
    out.push(0x30);
    encode_varint(&mut out, rem_len);
    out.extend_from_slice(&(tbytes.len() as u16).to_be_bytes());
    out.extend_from_slice(tbytes);
    out.extend_from_slice(payload);
    out
}

fn encode_varint(out: &mut Vec<u8>, mut val: usize) {
    loop {
        let mut byte = (val % 128) as u8;
        val /= 128;
        if val > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if val == 0 {
            break;
        }
    }
}

async fn read_mqtt_packet<S: AsyncRead + Unpin>(stream: &mut S) -> Option<(u8, Vec<u8>)> {
    let header = stream.read_u8().await.ok()?;
    let mut multiplier = 1usize;
    let mut value = 0usize;
    for _ in 0..4 {
        let encoded = stream.read_u8().await.ok()?;
        value += usize::from(encoded & 0x7F) * multiplier;
        if (encoded & 0x80) == 0 {
            break;
        }
        multiplier *= 128;
    }
    if value > 65_536 {
        return None;
    }
    let mut body = vec![0u8; value];
    stream.read_exact(&mut body).await.ok()?;
    Some((header, body))
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
