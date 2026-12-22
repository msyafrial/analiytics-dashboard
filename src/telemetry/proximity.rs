use crate::telemetry::ring_buffer::CircularRingBuffer;
use serde::{Deserialize, Serialize};

pub const PROX_HISTORY_SLOTS: usize = 60;
pub const MAX_PROX_CHART_CURVES: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProximityConfig {
    pub window_sec: u8,
    pub hysteresis_db: f32,
    pub confirm_sec: u8,
    pub fast_switch_db: f32,
    pub stale_after_sec: u8,
    pub stale_penalty_db: f32,
}

impl Default for ProximityConfig {
    fn default() -> Self {
        Self {
            window_sec: 5,
            hysteresis_db: 2.5,
            confirm_sec: 2,
            fast_switch_db: 8.0,
            stale_after_sec: 2,
            stale_penalty_db: 3.0,
        }
    }
}

impl ProximityConfig {
    pub fn sanitized(self) -> Self {
        let d = Self::default();
        let hyst = if self.hysteresis_db.is_finite() {
            self.hysteresis_db.clamp(0.0, 15.0)
        } else {
            d.hysteresis_db
        };
        let fast = if self.fast_switch_db.is_finite() {
            self.fast_switch_db.clamp(2.0, 25.0)
        } else {
            d.fast_switch_db
        };
        let pen = if self.stale_penalty_db.is_finite() {
            self.stale_penalty_db.clamp(0.0, 10.0)
        } else {
            d.stale_penalty_db
        };
        Self {
            window_sec: self.window_sec.clamp(1, 15),
            hysteresis_db: (hyst * 10.0).round() / 10.0,
            confirm_sec: self.confirm_sec.clamp(1, 10),
            fast_switch_db: (fast * 10.0).round() / 10.0,
            stale_after_sec: self.stale_after_sec.clamp(1, 10),
            stale_penalty_db: (pen * 10.0).round() / 10.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SecBucket {
    pub sum: i32,
    pub cnt: u16,
}

#[derive(Clone, Debug)]
pub struct SecRssiHistory {
    cur_sum: i32,
    cur_cnt: u16,
    last_commit_ms: u64,
    ring: CircularRingBuffer<SecBucket>,
}

impl SecRssiHistory {
    pub fn new(initial_rssi: i8, now_ms: u64) -> Self {
        Self {
            cur_sum: i32::from(initial_rssi),
            cur_cnt: 1,
            last_commit_ms: now_ms,
            ring: CircularRingBuffer::new(PROX_HISTORY_SLOTS),
        }
    }

    pub fn record_packet(&mut self, rssi: i8) {
        self.cur_sum = self.cur_sum.saturating_add(i32::from(rssi));
        self.cur_cnt = self.cur_cnt.saturating_add(1);
    }

    pub fn commit_second(&mut self, now_ms: u64) {
        self.ring.push(SecBucket {
            sum: self.cur_sum,
            cnt: self.cur_cnt,
        });
        self.cur_sum = 0;
        self.cur_cnt = 0;
        self.last_commit_ms = now_ms;
    }

    pub fn buckets_oldest_first(&self) -> Vec<SecBucket> {
        if self.ring.is_empty() && self.cur_cnt > 0 {
            return vec![SecBucket {
                sum: self.cur_sum,
                cnt: self.cur_cnt,
            }];
        }
        self.ring.iter_oldest_first().copied().collect()
    }

    pub fn last_ts_ms(&self) -> u64 {
        self.last_commit_ms
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ProximityPoint {
    pub ts_ms: u64,
    pub score: Option<f32>,
    pub packets: u16,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProximityCurve {
    pub node_id: String,
    pub color_index: usize,
    pub last_score: Option<f32>,
    pub window_packets: u16,
    pub points: Vec<ProximityPoint>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProximityWinnerSlot {
    pub ts_ms: u64,
    pub winner: Option<String>,
    pub color_index: Option<usize>,
    pub switched: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProximityNodeSummary {
    pub node_id: String,
    pub rank: usize,
    pub color_index: Option<usize>,
    pub is_winner: bool,
    pub last_score: Option<f32>,
    pub delta_vs_winner: Option<f32>,
    pub window_packets: u16,
    pub win_secs_60s: u16,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProximitySeriesPayload {
    pub mac: String,
    pub config: ProximityConfig,
    pub visible_slots: usize,
    pub current_winner: Option<String>,
    pub winner_color_index: Option<usize>,
    pub winner_score: Option<f32>,
    pub runner_up_delta: Option<f32>,
    pub switches_60s: u32,
    pub winners: Vec<ProximityWinnerSlot>,
    pub curves: Vec<ProximityCurve>,
    pub nodes: Vec<ProximityNodeSummary>,
}

pub fn evaluate_proximity_series(
    mac: String,
    inputs: Vec<(String, Vec<SecBucket>, u64)>,
    cfg: ProximityConfig,
) -> ProximitySeriesPayload {
    let cfg = cfg.sanitized();
    let ref_len = inputs
        .iter()
        .map(|(_, b, _)| b.len())
        .max()
        .unwrap_or(0)
        .min(PROX_HISTORY_SLOTS);
    let anchor_ms = inputs.iter().map(|(_, _, ts)| *ts).max().unwrap_or(0);

    if ref_len == 0 || inputs.is_empty() {
        return ProximitySeriesPayload {
            mac,
            config: cfg,
            visible_slots: PROX_HISTORY_SLOTS,
            current_winner: None,
            winner_color_index: None,
            winner_score: None,
            runner_up_delta: None,
            switches_60s: 0,
            winners: Vec::new(),
            curves: Vec::new(),
            nodes: Vec::new(),
        };
    }

    let w = usize::from(cfg.window_sec);
    let stale_after = usize::from(cfg.stale_after_sec);
    let slot_ts = |slot: usize| -> u64 {
        let age = (ref_len - 1 - slot) as u64;
        anchor_ms.saturating_sub(age * 1_000)
    };

    struct PreparedNode {
        node_id: String,
        points: Vec<ProximityPoint>,
        last_pkt_at: Vec<Option<usize>>,
    }

    let mut prepared: Vec<PreparedNode> = Vec::with_capacity(inputs.len());
    for (node_id, buckets, _) in inputs {
        let trimmed = if buckets.len() > ref_len {
            &buckets[buckets.len() - ref_len..]
        } else {
            &buckets[..]
        };
        let pad = ref_len - trimmed.len();
        let mut aligned = vec![SecBucket::default(); ref_len];
        aligned[pad..].copy_from_slice(trimmed);

        let mut points = Vec::with_capacity(ref_len);
        let mut last_pkt_at = Vec::with_capacity(ref_len);
        let mut last_pkt_slot: Option<usize> = None;
        let mut any_valid = false;

        for slot in 0..ref_len {
            if aligned[slot].cnt > 0 {
                last_pkt_slot = Some(slot);
            }
            last_pkt_at.push(last_pkt_slot);

            let start = slot.saturating_sub(w - 1);
            let mut tot_sum: i64 = 0;
            let mut tot_cnt: u32 = 0;
            for b in &aligned[start..=slot] {
                tot_sum += i64::from(b.sum);
                tot_cnt += u32::from(b.cnt);
            }

            let score = if tot_cnt > 0 {
                any_valid = true;
                let mean = tot_sum as f32 / tot_cnt as f32;
                let silent_s = last_pkt_slot.map_or(0, |lp| slot.saturating_sub(lp));
                let pen = silent_s.saturating_sub(stale_after) as f32 * cfg.stale_penalty_db;
                let s = (mean - pen).clamp(-110.0, -5.0);
                Some((s * 10.0).round() / 10.0)
            } else {
                None
            };

            points.push(ProximityPoint {
                ts_ms: slot_ts(slot),
                score,
                packets: tot_cnt.min(u32::from(u16::MAX)) as u16,
            });
        }

        if any_valid {
            prepared.push(PreparedNode {
                node_id,
                points,
                last_pkt_at,
            });
        }
    }

    prepared.sort_by(|a, b| a.node_id.cmp(&b.node_id));

    if prepared.is_empty() {
        return ProximitySeriesPayload {
            mac,
            config: cfg,
            visible_slots: PROX_HISTORY_SLOTS,
            current_winner: None,
            winner_color_index: None,
            winner_score: None,
            runner_up_delta: None,
            switches_60s: 0,
            winners: Vec::new(),
            curves: Vec::new(),
            nodes: Vec::new(),
        };
    }

    let mut locked: Option<usize> = None;
    let mut candidate: Option<usize> = None;
    let mut streak: u8 = 0;
    let mut switches_60s: u32 = 0;
    let mut win_secs: Vec<u16> = vec![0; prepared.len()];
    let mut winner_indices: Vec<(Option<usize>, bool)> = Vec::with_capacity(ref_len);

    for slot in 0..ref_len {
        let mut best: Option<(usize, f32)> = None;
        for (idx, node) in prepared.iter().enumerate() {
            if let Some(s) = node.points[slot].score
                && best.is_none_or(|(_, bs)| s > bs)
            {
                best = Some((idx, s));
            }
        }

        let mut switched = false;
        if let Some((best_idx, best_score)) = best {
            match locked {
                None => {
                    locked = Some(best_idx);
                    candidate = None;
                    streak = 0;
                }
                Some(cur_idx) if cur_idx == best_idx => {
                    candidate = None;
                    streak = 0;
                }
                Some(cur_idx) => {
                    let cur_score = prepared[cur_idx].points[slot].score.unwrap_or(-120.0);
                    let diff = best_score - cur_score;
                    let cur_silent = prepared[cur_idx].last_pkt_at[slot]
                        .map_or(usize::MAX, |lp| slot.saturating_sub(lp));

                    if diff >= cfg.fast_switch_db || cur_silent > stale_after + 1 {
                        locked = Some(best_idx);
                        switches_60s += 1;
                        switched = true;
                        candidate = None;
                        streak = 0;
                    } else if diff >= cfg.hysteresis_db {
                        streak = if candidate == Some(best_idx) {
                            streak.saturating_add(1)
                        } else {
                            1
                        };
                        candidate = Some(best_idx);
                        if streak >= cfg.confirm_sec {
                            locked = Some(best_idx);
                            switches_60s += 1;
                            switched = true;
                            candidate = None;
                            streak = 0;
                        }
                    } else {
                        candidate = None;
                        streak = 0;
                    }
                }
            }
        }

        if let Some(w_idx) = locked {
            win_secs[w_idx] = win_secs[w_idx].saturating_add(1);
        }
        winner_indices.push((locked, switched));
    }

    let last_slot = ref_len - 1;
    let mut ranked: Vec<usize> = (0..prepared.len()).collect();
    ranked.sort_by(|&a, &b| {
        let sa = prepared[a].points[last_slot].score;
        let sb = prepared[b].points[last_slot].score;
        let best_a = prepared[a]
            .points
            .iter()
            .filter_map(|p| p.score)
            .max_by(|x, y| x.total_cmp(y))
            .unwrap_or(-120.0);
        let best_b = prepared[b]
            .points
            .iter()
            .filter_map(|p| p.score)
            .max_by(|x, y| x.total_cmp(y))
            .unwrap_or(-120.0);
        sb.is_some()
            .cmp(&sa.is_some())
            .then_with(|| sb.unwrap_or(-120.0).total_cmp(&sa.unwrap_or(-120.0)))
            .then_with(|| best_b.total_cmp(&best_a))
            .then_with(|| prepared[a].node_id.cmp(&prepared[b].node_id))
    });

    let mut chart_indices: Vec<usize> =
        ranked.iter().copied().take(MAX_PROX_CHART_CURVES).collect();
    if let Some(w_idx) = locked
        && !chart_indices.contains(&w_idx)
        && !chart_indices.is_empty()
    {
        let last_pos = chart_indices.len() - 1;
        chart_indices[last_pos] = w_idx;
    }
    chart_indices.sort_by(|&a, &b| prepared[a].node_id.cmp(&prepared[b].node_id));

    let mut color_map: Vec<Option<usize>> = vec![None; prepared.len()];
    for (color_idx, &node_idx) in chart_indices.iter().enumerate() {
        color_map[node_idx] = Some(color_idx);
    }

    let winners = winner_indices
        .into_iter()
        .enumerate()
        .map(|(slot, (w_opt, switched))| ProximityWinnerSlot {
            ts_ms: slot_ts(slot),
            winner: w_opt.map(|i| prepared[i].node_id.clone()),
            color_index: w_opt.map(|i| color_map[i].unwrap_or(5)),
            switched,
        })
        .collect();

    let current_winner = locked.map(|i| prepared[i].node_id.clone());
    let winner_color_index = locked.and_then(|i| color_map[i]);
    let winner_score = locked.and_then(|i| prepared[i].points[last_slot].score);
    let runner_up_delta = if let (Some(w_idx), Some(w_score)) = (locked, winner_score) {
        let best_other = prepared
            .iter()
            .enumerate()
            .filter(|(idx, _)| *idx != w_idx)
            .filter_map(|(_, n)| n.points[last_slot].score)
            .max_by(|a, b| a.total_cmp(b));
        best_other.map(|o| ((w_score - o) * 10.0).round() / 10.0)
    } else {
        None
    };

    let nodes = ranked
        .iter()
        .enumerate()
        .map(|(pos, &node_idx)| {
            let last_pt = prepared[node_idx].points.last();
            let last_score = last_pt.and_then(|p| p.score);
            let is_winner = locked == Some(node_idx);
            let delta_vs_winner = if is_winner {
                Some(0.0)
            } else {
                match (last_score, winner_score) {
                    (Some(ls), Some(ws)) => Some(((ls - ws) * 10.0).round() / 10.0),
                    _ => None,
                }
            };
            ProximityNodeSummary {
                node_id: prepared[node_idx].node_id.clone(),
                rank: pos + 1,
                color_index: color_map[node_idx],
                is_winner,
                last_score,
                delta_vs_winner,
                window_packets: last_pt.map_or(0, |p| p.packets),
                win_secs_60s: win_secs[node_idx],
            }
        })
        .collect();

    let curves = chart_indices
        .into_iter()
        .enumerate()
        .map(|(color_idx, node_idx)| {
            let node = &prepared[node_idx];
            let last_pt = node.points.last();
            ProximityCurve {
                node_id: node.node_id.clone(),
                color_index: color_idx,
                last_score: last_pt.and_then(|p| p.score),
                window_packets: last_pt.map_or(0, |p| p.packets),
                points: node.points.clone(),
            }
        })
        .collect();

    ProximitySeriesPayload {
        mac,
        config: cfg,
        visible_slots: PROX_HISTORY_SLOTS,
        current_winner,
        winner_color_index,
        winner_score,
        runner_up_delta,
        switches_60s,
        winners,
        curves,
        nodes,
    }
}
