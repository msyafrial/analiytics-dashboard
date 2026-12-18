use crate::security::topic_guard::{DemuxedTopic, ReaderTopicPolicy, demux_mqtt_topic_with_reader};
use crate::telemetry::ble_decoder::decode_ble_frame;
use crate::telemetry::filter_engine::ActiveFilterRules;
use crate::telemetry::frame44::{MqttBleFrame44, iter_frame_chunks};
use crate::telemetry::gateway_fleet::{GatewayFleet, GatewayStatusPayload};
use crate::telemetry::reader::ReaderTelemetryState;
use crate::telemetry::reader::parser::{
    ReaderBeaconFrame, ReaderDecodeError, parse_reader_hb_code, peek_reader_code,
};
use crate::telemetry::reader::registry::ReaderDropRecord;
use crate::telemetry::registry::BeaconRegistry;
use crate::telemetry::types::{DropReason, GatewayId, GatewayKey, MacAddress, TopicPrefix};
use ahash::RandomState;
use bytes::Bytes;
use compact_str::{CompactString, format_compact};
use dashmap::DashMap;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::hash::{BuildHasher, Hash, Hasher};
use std::sync::Arc;
use tokio::sync::oneshot;

#[derive(Clone, Debug)]
pub struct RawMqttPacket {
    pub topic: String,
    pub payload: Bytes,
    pub received_ms: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CommandAckResponse {
    pub res: String,
    pub code: u8,
    pub cmd: String,
    pub seq: u32,
    pub timestamp: u64,
}

#[derive(Default)]
pub struct CommandAckRegistry {
    pending: DashMap<(GatewayKey, u32), oneshot::Sender<CommandAckResponse>, RandomState>,
}

impl CommandAckRegistry {
    pub fn register(&self, key: GatewayKey, seq: u32) -> oneshot::Receiver<CommandAckResponse> {
        let (tx, rx) = oneshot::channel();
        self.pending.insert((key, seq), tx);
        rx
    }

    pub fn cancel(&self, key: &GatewayKey, seq: u32) {
        self.pending.remove(&(key.clone(), seq));
    }

    pub fn resolve(&self, key: &GatewayKey, payload: &[u8]) {
        let Ok(ack) = serde_json::from_slice::<CommandAckResponse>(payload) else {
            return;
        };
        if let Some((_, tx)) = self.pending.remove(&(key.clone(), ack.seq)) {
            let _ = tx.send(ack);
        }
    }
}

pub struct WorkerPool {
    shards: Vec<flume::Sender<RawMqttPacket>>,
    receivers: Mutex<Vec<flume::Receiver<RawMqttPacket>>>,
    shard_hasher: RandomState,
    allowed_prefixes: Arc<parking_lot::RwLock<Vec<TopicPrefix>>>,
    reader_policy: Arc<parking_lot::RwLock<ReaderTopicPolicy>>,
    fleet: Arc<GatewayFleet>,
    registry: Arc<BeaconRegistry>,
    filter_rules: Arc<parking_lot::RwLock<ActiveFilterRules>>,
    cmd_acks: Arc<CommandAckRegistry>,
    reader: Arc<ReaderTelemetryState>,
}

impl WorkerPool {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        worker_count: usize,
        channel_capacity: usize,
        allowed_prefixes: Arc<parking_lot::RwLock<Vec<TopicPrefix>>>,
        reader_policy: Arc<parking_lot::RwLock<ReaderTopicPolicy>>,
        fleet: Arc<GatewayFleet>,
        registry: Arc<BeaconRegistry>,
        filter_rules: Arc<parking_lot::RwLock<ActiveFilterRules>>,
        cmd_acks: Arc<CommandAckRegistry>,
        reader: Arc<ReaderTelemetryState>,
    ) -> Arc<Self> {
        let count = worker_count.max(1);
        let cap_per_shard = (channel_capacity / count).max(256);
        let mut senders = Vec::with_capacity(count);
        let mut receivers = Vec::with_capacity(count);

        for _ in 0..count {
            let (tx, rx) = flume::bounded::<RawMqttPacket>(cap_per_shard);
            senders.push(tx);
            receivers.push(rx);
        }

        Arc::new(Self {
            shards: senders,
            receivers: Mutex::new(receivers),
            shard_hasher: RandomState::new(),
            allowed_prefixes,
            reader_policy,
            fleet,
            registry,
            filter_rules,
            cmd_acks,
            reader,
        })
    }

    pub fn start(&self) {
        let pending = std::mem::take(&mut *self.receivers.lock());
        for rx in pending {
            let pfx = Arc::clone(&self.allowed_prefixes);
            let rdr_pol = Arc::clone(&self.reader_policy);
            let fl = Arc::clone(&self.fleet);
            let rg = Arc::clone(&self.registry);
            let fr = Arc::clone(&self.filter_rules);
            let acks = Arc::clone(&self.cmd_acks);
            let rdr = Arc::clone(&self.reader);

            tokio::spawn(async move {
                while let Ok(pkt) = rx.recv_async().await {
                    process_raw_packet_with_reader(
                        pkt,
                        &pfx,
                        &rdr_pol.read(),
                        &fl,
                        &rg,
                        &fr,
                        &acks,
                        Some(&rdr),
                    );
                }
            });
        }
    }

    pub fn dispatch(&self, packet: RawMqttPacket) {
        let received_ms = packet.received_ms;
        let prefixes = self.allowed_prefixes.read();
        let reader_policy = self.reader_policy.read();
        let Some(demuxed) = demux_mqtt_topic_with_reader(&packet.topic, &prefixes, &reader_policy)
        else {
            self.registry
                .record_drop_counter_only(DropReason::TopicAnomaly, 1, received_ms);
            return;
        };
        drop(prefixes);
        drop(reader_policy);

        let shard_idx = match &demuxed {
            DemuxedTopic::Data { prefix, gateway_id }
            | DemuxedTopic::InfoStatus { prefix, gateway_id }
            | DemuxedTopic::CommandResponse { prefix, gateway_id } => {
                self.shard_for(prefix, gateway_id)
            }
            DemuxedTopic::Heartbeat { prefix } => {
                let raw_id = std::str::from_utf8(&packet.payload).unwrap_or("");
                match GatewayId::parse(raw_id) {
                    Ok(gw_id) => self.shard_for(prefix, &gw_id),
                    Err(_) => 0,
                }
            }
            DemuxedTopic::ReaderData => peek_reader_code(&packet.payload)
                .map(|code| self.shard_for_str(code.as_str()))
                .unwrap_or(0),
            DemuxedTopic::ReaderHeartbeat => parse_reader_hb_code(&packet.payload)
                .map(|code| self.shard_for_str(code.as_str()))
                .unwrap_or(0),
        };

        if self.shards[shard_idx].try_send(packet).is_err() {
            match demuxed {
                DemuxedTopic::ReaderData | DemuxedTopic::ReaderHeartbeat => {
                    self.reader
                        .registry
                        .record_drop_counter_only(DropReason::RateBufferOverflow, received_ms);
                }
                _ => {
                    self.registry.record_drop_counter_only(
                        DropReason::RateBufferOverflow,
                        1,
                        received_ms,
                    );
                }
            }
        }
    }

    fn shard_for(&self, prefix: &TopicPrefix, gateway_id: &GatewayId) -> usize {
        let mut hasher = self.shard_hasher.build_hasher();
        prefix.hash(&mut hasher);
        gateway_id.hash(&mut hasher);
        (hasher.finish() as usize) % self.shards.len()
    }

    fn shard_for_str(&self, key: &str) -> usize {
        (self.shard_hasher.hash_one(key) as usize) % self.shards.len()
    }
}

pub fn process_raw_packet(
    pkt: RawMqttPacket,
    allowed_prefixes: &parking_lot::RwLock<Vec<TopicPrefix>>,
    fleet: &GatewayFleet,
    registry: &BeaconRegistry,
    filter_rules: &parking_lot::RwLock<ActiveFilterRules>,
    cmd_acks: &CommandAckRegistry,
) {
    process_raw_packet_with_reader(
        pkt,
        allowed_prefixes,
        &ReaderTopicPolicy::default(),
        fleet,
        registry,
        filter_rules,
        cmd_acks,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn process_raw_packet_with_reader(
    pkt: RawMqttPacket,
    allowed_prefixes: &parking_lot::RwLock<Vec<TopicPrefix>>,
    reader_policy: &ReaderTopicPolicy,
    fleet: &GatewayFleet,
    registry: &BeaconRegistry,
    filter_rules: &parking_lot::RwLock<ActiveFilterRules>,
    cmd_acks: &CommandAckRegistry,
    reader_state: Option<&ReaderTelemetryState>,
) {
    let demuxed = {
        let prefixes = allowed_prefixes.read();
        demux_mqtt_topic_with_reader(&pkt.topic, &prefixes, reader_policy)
    };
    let Some(demuxed) = demuxed else {
        registry.record_drop_counter_only(DropReason::TopicAnomaly, 1, pkt.received_ms);
        return;
    };

    match demuxed {
        DemuxedTopic::Heartbeat { prefix } => {
            if let Ok(raw_id) = std::str::from_utf8(&pkt.payload)
                && let Ok(gw_id) = GatewayId::parse(raw_id)
            {
                fleet.record_heartbeat(&prefix, &gw_id, pkt.received_ms);
            }
        }
        DemuxedTopic::InfoStatus { prefix, gateway_id } => {
            if let Ok(info) = serde_json::from_slice::<GatewayStatusPayload>(&pkt.payload) {
                fleet.record_status_json(&prefix, &gateway_id, &info, pkt.received_ms);
            }
        }
        DemuxedTopic::CommandResponse { prefix, gateway_id } => {
            let key = GatewayKey::new(prefix, gateway_id);
            cmd_acks.resolve(&key, &pkt.payload);
        }
        DemuxedTopic::Data { prefix, gateway_id } => {
            handle_data_batch(
                &prefix,
                &gateway_id,
                &pkt.payload,
                pkt.received_ms,
                fleet,
                registry,
                filter_rules,
            );
        }
        DemuxedTopic::ReaderHeartbeat => {
            if let Some(rdr) = reader_state {
                handle_reader_heartbeat(&pkt.payload, pkt.received_ms, rdr);
            }
        }
        DemuxedTopic::ReaderData => {
            if let Some(rdr) = reader_state {
                handle_reader_data(&pkt.payload, pkt.received_ms, rdr);
            }
        }
    }
}

fn handle_reader_heartbeat(payload: &[u8], now_ms: u64, state: &ReaderTelemetryState) {
    match parse_reader_hb_code(payload) {
        Ok(code) => state.fleet.record_heartbeat(code.as_str(), now_ms),
        Err(_) => state.registry.record_dropped(ReaderDropRecord {
            reader_code: "",
            major: None,
            minor: None,
            rssi: 0,
            reason: DropReason::TopicAnomaly,
            detail: format_compact!("invalid_hb_len={}", payload.len()),
            now_ms,
        }),
    }
}

fn handle_reader_data(payload: &[u8], now_ms: u64, state: &ReaderTelemetryState) {
    state.registry.record_received();
    let frame = match ReaderBeaconFrame::parse(payload) {
        Ok(f) => f,
        Err(ReaderDecodeError::PayloadTooShort(len)) => {
            state.registry.record_dropped(ReaderDropRecord {
                reader_code: "",
                major: None,
                minor: None,
                rssi: 0,
                reason: DropReason::MalformedFrame,
                detail: format_compact!("len={len} (<34B)"),
                now_ms,
            });
            return;
        }
        Err(ReaderDecodeError::InvalidReaderCode) => {
            state.registry.record_dropped(ReaderDropRecord {
                reader_code: "",
                major: None,
                minor: None,
                rssi: 0,
                reason: DropReason::TopicAnomaly,
                detail: CompactString::const_new("invalid_reader_code"),
                now_ms,
            });
            return;
        }
    };

    if !state
        .fleet
        .ensure_reader(frame.reader_code.as_str(), now_ms)
    {
        state.registry.record_dropped(ReaderDropRecord {
            reader_code: frame.reader_code.as_str(),
            major: Some(frame.major),
            minor: Some(frame.minor),
            rssi: frame.rssi,
            reason: DropReason::TopicAnomaly,
            detail: CompactString::const_new("reader_cap"),
            now_ms,
        });
        return;
    }

    if !state.fleet.allow_packet(frame.reader_code.as_str(), now_ms) {
        state.registry.record_dropped(ReaderDropRecord {
            reader_code: frame.reader_code.as_str(),
            major: Some(frame.major),
            minor: Some(frame.minor),
            rssi: frame.rssi,
            reason: DropReason::RateBufferOverflow,
            detail: CompactString::const_new("rate_limit"),
            now_ms,
        });
        return;
    }

    let rules = state.filter_rules.read().clone();
    if let Err(reason) = rules.evaluate(&frame) {
        state
            .fleet
            .record_drop(frame.reader_code.as_str(), reason, now_ms);
        state.registry.record_dropped(ReaderDropRecord {
            reader_code: frame.reader_code.as_str(),
            major: Some(frame.major),
            minor: Some(frame.minor),
            rssi: frame.rssi,
            reason,
            detail: format_compact!("M{}:m{} · {} dBm", frame.major, frame.minor, frame.rssi),
            now_ms,
        });
        return;
    }

    state.fleet.record_accepted(frame.reader_code.as_str());
    state.registry.record_accepted(&frame, now_ms);
}

fn handle_data_batch(
    prefix: &TopicPrefix,
    gateway_id: &GatewayId,
    payload: &[u8],
    now_ms: u64,
    fleet: &GatewayFleet,
    registry: &BeaconRegistry,
    filter_rules: &parking_lot::RwLock<ActiveFilterRules>,
) {
    if !fleet.ensure_gateway(prefix, gateway_id, now_ms) {
        registry.record_drop_counter_only(DropReason::TopicAnomaly, 1, now_ms);
        return;
    }

    let gw_key = GatewayKey::new(prefix.clone(), gateway_id.clone());
    let Ok(chunks) = iter_frame_chunks(payload) else {
        registry.record_dropped(
            &gw_key,
            MacAddress([0; 6]),
            -99,
            DropReason::MalformedFrame,
            format_compact!("batch_len={}", payload.len()),
            now_ms,
        );
        fleet.record_drop(&gw_key, DropReason::MalformedFrame, now_ms);
        return;
    };

    let frame_count = (payload.len() / 44) as u64;
    registry.record_received(frame_count);
    if !fleet.allow_data_batch(&gw_key, frame_count, now_ms) {
        registry.record_drop_counter_only(DropReason::RateBufferOverflow, frame_count, now_ms);
        return;
    }

    let rules = filter_rules.read().clone();
    let now_epoch = now_ms / 1000;

    for chunk in chunks {
        let frame = match MqttBleFrame44::parse_single(chunk) {
            Ok(f) => f,
            Err(_) => {
                let mac = MacAddress([chunk[4], chunk[5], chunk[6], chunk[7], chunk[8], chunk[9]]);
                let rssi = chunk[11] as i8;
                fleet.record_drop(&gw_key, DropReason::MalformedFrame, now_ms);
                registry.record_dropped(
                    &gw_key,
                    mac,
                    rssi,
                    DropReason::MalformedFrame,
                    format_compact!("ad_len={}", chunk[12]),
                    now_ms,
                );
                continue;
            }
        };

        let decoded = decode_ble_frame(&frame);
        if let Err(reason) = rules.evaluate(&frame, &decoded, now_epoch) {
            fleet.record_drop(&gw_key, reason, now_ms);
            registry.record_dropped(
                &gw_key,
                frame.mac,
                frame.rssi.0,
                reason,
                format_compact!("{} · {} dBm", decoded.protocol.code(), frame.rssi.0),
                now_ms,
            );
            continue;
        }

        fleet.record_accepted(&gw_key);
        registry.record_accepted(&gw_key, &frame, decoded, now_ms);
    }
}
