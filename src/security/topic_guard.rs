use crate::telemetry::types::{GatewayId, TopicPrefix};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReaderTopicPolicy {
    pub enabled: bool,
    pub data_filters: Vec<String>,
    pub hb_topic: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DemuxedTopic {
    Data {
        prefix: TopicPrefix,
        gateway_id: GatewayId,
    },
    InfoStatus {
        prefix: TopicPrefix,
        gateway_id: GatewayId,
    },
    Heartbeat {
        prefix: TopicPrefix,
    },
    CommandResponse {
        prefix: TopicPrefix,
        gateway_id: GatewayId,
    },
    ReaderData,
    ReaderHeartbeat,
}

pub fn demux_mqtt_topic(topic: &str, allowed_prefixes: &[TopicPrefix]) -> Option<DemuxedTopic> {
    demux_mqtt_topic_with_reader(topic, allowed_prefixes, &ReaderTopicPolicy::default())
}

pub fn demux_mqtt_topic_with_reader(
    topic: &str,
    allowed_prefixes: &[TopicPrefix],
    reader_policy: &ReaderTopicPolicy,
) -> Option<DemuxedTopic> {
    if topic.is_empty()
        || topic.starts_with('$')
        || topic.contains('+')
        || topic.contains('#')
        || topic.bytes().any(|b| b.is_ascii_control())
    {
        return None;
    }

    if let Some(gateway_topic) = demux_gateway_topic(topic, allowed_prefixes) {
        return Some(gateway_topic);
    }

    if reader_policy.enabled {
        if !reader_policy.hb_topic.is_empty() && topic == reader_policy.hb_topic {
            return Some(DemuxedTopic::ReaderHeartbeat);
        }
        if reader_policy
            .data_filters
            .iter()
            .any(|filter| mqtt_topic_matches(filter, topic))
        {
            return Some(DemuxedTopic::ReaderData);
        }
    }

    None
}

fn demux_gateway_topic(topic: &str, allowed_prefixes: &[TopicPrefix]) -> Option<DemuxedTopic> {
    let mut segments = topic.split('/');
    let prefix_raw = segments.next()?;
    let prefix = TopicPrefix::parse(prefix_raw).ok()?;
    if !allowed_prefixes.is_empty() && !allowed_prefixes.contains(&prefix) {
        return None;
    }

    let channel = segments.next()?;
    match channel {
        "hb" => {
            if segments.next().is_some() {
                return None;
            }
            Some(DemuxedTopic::Heartbeat { prefix })
        }
        "data" => {
            let gateway_id = GatewayId::parse(segments.next()?).ok()?;
            if segments.next().is_some() {
                return None;
            }
            Some(DemuxedTopic::Data { prefix, gateway_id })
        }
        "res" => {
            let gateway_id = GatewayId::parse(segments.next()?).ok()?;
            if segments.next().is_some() {
                return None;
            }
            Some(DemuxedTopic::CommandResponse { prefix, gateway_id })
        }
        "info" => {
            let gateway_id = GatewayId::parse(segments.next()?).ok()?;
            if segments.next()? != "status" || segments.next().is_some() {
                return None;
            }
            Some(DemuxedTopic::InfoStatus { prefix, gateway_id })
        }
        _ => None,
    }
}

pub fn mqtt_topic_matches(filter: &str, topic: &str) -> bool {
    if filter.is_empty() || topic.is_empty() {
        return false;
    }
    let f_parts: Vec<&str> = filter.split('/').collect();
    let t_parts: Vec<&str> = topic.split('/').collect();
    for (idx, fp) in f_parts.iter().enumerate() {
        if *fp == "#" {
            return idx + 1 == f_parts.len();
        }
        let Some(tp) = t_parts.get(idx) else {
            return false;
        };
        if *fp != "+" && fp != tp {
            return false;
        }
    }
    f_parts.len() == t_parts.len()
}

pub fn build_prefix_subscriptions(prefixes: &[TopicPrefix]) -> Vec<String> {
    let mut subs = Vec::with_capacity(prefixes.len() * 4);
    for prefix in prefixes {
        let p = prefix.as_str();
        subs.push(format!("{p}/data/+"));
        subs.push(format!("{p}/info/+/status"));
        subs.push(format!("{p}/hb"));
        subs.push(format!("{p}/res/+"));
    }
    subs
}

pub fn build_subscriptions(
    prefixes: &[TopicPrefix],
    reader_policy: &ReaderTopicPolicy,
) -> Vec<String> {
    let mut subs = build_prefix_subscriptions(prefixes);
    if reader_policy.enabled {
        for filter in &reader_policy.data_filters {
            if !filter.is_empty() && !subs.contains(filter) {
                subs.push(filter.clone());
            }
        }
        if !reader_policy.hb_topic.is_empty() && !subs.contains(&reader_policy.hb_topic) {
            subs.push(reader_policy.hb_topic.clone());
        }
    }
    subs
}

pub fn build_cmd_topic(prefix: &TopicPrefix, gateway_id: &GatewayId) -> String {
    format!("{}/cmd/{}", prefix.as_str(), gateway_id.as_str())
}
