use crate::telemetry::aggregator::{PerfPoint, TelemetryAggregator};
use crate::telemetry::gateway_fleet::{GatewayFleet, current_epoch_ms};
use crate::telemetry::proximity::{ProximityConfig, ProximitySeriesPayload};
use crate::telemetry::registry::{
    BeaconRegistry, RssiChartSeriesPayload, UniqueIbeaconPageQuery, UniquePageQuery,
};
use crate::telemetry::supervisor::MqttSupervisor;
use crate::telemetry::types::{DropReason, GatewayId, GatewayKey, MacAddress, TopicPrefix};
use ahash::RandomState;
use compact_str::CompactString;
use minijinja::{AutoEscape, Environment, path_loader};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InspectorTab {
    Fifo,
    Unique,
    Ibeacon,
    Dropped,
    Gateways,
}

impl InspectorTab {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fifo => "fifo",
            Self::Unique => "unique",
            Self::Ibeacon => "ibeacon",
            Self::Dropped => "dropped",
            Self::Gateways => "gateways",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ViewportSubscription {
    pub scopes: Vec<GatewayKey>,
    pub active_tab: InspectorTab,
    pub search_query: CompactString,
    pub unique_page: u32,
    pub drop_reason_filter: Option<u8>,
    pub expanded_macs: HashSet<MacAddress>,
    pub expanded_ibeacons: HashSet<CompactString>,
    pub expanded_frames: HashSet<CompactString>,
    pub raw_open_keys: HashSet<CompactString>,
    pub rssi_mac: Option<MacAddress>,
    pub rssi_user_cleared: bool,
    pub rssi_window_sec: u8,
    pub proximity_cfg: ProximityConfig,
    pub mac_combobox_query: CompactString,
    pub is_admin: bool,
}

impl ViewportSubscription {
    pub fn new(is_admin: bool) -> Self {
        Self {
            scopes: Vec::new(),
            active_tab: InspectorTab::Unique,
            search_query: CompactString::const_new(""),
            unique_page: 1,
            drop_reason_filter: None,
            expanded_macs: HashSet::new(),
            expanded_ibeacons: HashSet::new(),
            expanded_frames: HashSet::new(),
            raw_open_keys: HashSet::new(),
            rssi_mac: None,
            rssi_user_cleared: false,
            rssi_window_sec: 60,
            proximity_cfg: ProximityConfig::default(),
            mac_combobox_query: CompactString::const_new(""),
            is_admin,
        }
    }

    pub fn sync_pinned_mac(&mut self, registry: &BeaconRegistry) {
        let scope_ref = self.scopes.as_slice();
        if let Some(mac) = self.rssi_mac
            && !registry.contains_mac_in_scope(mac, scope_ref)
        {
            self.rssi_mac = None;
        }
        if self.rssi_mac.is_none() && !self.rssi_user_cleared {
            self.rssi_mac = registry.first_mac_in_scope(scope_ref);
        }
    }

    pub fn apply_intent(&mut self, intent: ViewportIntent) {
        if let Some(raw_list) = intent.scopes {
            let mut next = Vec::new();
            for item in raw_list {
                for key in parse_scope_keys(&item) {
                    next.push(key);
                }
            }
            next.sort();
            next.dedup();
            self.scopes = next;
            self.unique_page = 1;
            self.rssi_user_cleared = false;
        } else if let Some(scope_raw) = intent.scope {
            self.scopes = parse_scope_keys(&scope_raw);
            self.unique_page = 1;
            self.rssi_user_cleared = false;
        }
        if let Some(tab) = intent.active_tab {
            if self.active_tab != tab {
                self.unique_page = 1;
            }
            self.active_tab = tab;
        }
        if let Some(q) = intent.search_query {
            self.search_query = CompactString::from(q.trim());
            self.unique_page = 1;
        }
        if let Some(page) = intent.unique_page {
            self.unique_page = page.max(1);
        }
        if let Some(reason_code) = intent.drop_reason_filter {
            self.drop_reason_filter = (reason_code >= 0).then_some(reason_code as u8);
        }
        if let Some(mac_str) = intent.toggle_mac
            && let Ok(mac) = MacAddress::parse(&mac_str)
            && !self.expanded_macs.remove(&mac)
        {
            self.expanded_macs.insert(mac);
        }
        if let Some(beacon_key) = intent.toggle_ibeacon {
            let k = CompactString::from(beacon_key);
            if !self.expanded_ibeacons.remove(&k) {
                self.expanded_ibeacons.insert(k);
            }
        }
        if let Some(frame_key) = intent.toggle_frame {
            let k = CompactString::from(frame_key);
            if !self.expanded_frames.remove(&k) {
                self.expanded_frames.insert(k);
            }
        }
        if let Some(raw_key) = intent.toggle_raw {
            let k = CompactString::from(raw_key);
            if !self.raw_open_keys.remove(&k) {
                self.raw_open_keys.insert(k);
            }
        }
        if let Some(mac_str) = intent.rssi_mac {
            if mac_str.trim().is_empty() {
                self.rssi_mac = None;
                self.rssi_user_cleared = true;
            } else if let Ok(mac) = MacAddress::parse(&mac_str) {
                self.rssi_mac = Some(mac);
                self.rssi_user_cleared = false;
            }
        }
        if let Some(win) = intent.rssi_window_sec {
            self.rssi_window_sec = if win <= 10 { 10 } else { 60 };
        }
        let mut prox_dirty = false;
        if let Some(pw) = intent.prox_window_sec {
            self.proximity_cfg.window_sec = pw;
            prox_dirty = true;
        }
        if let Some(ph) = intent.prox_hysteresis_db {
            self.proximity_cfg.hysteresis_db = ph;
            prox_dirty = true;
        }
        if let Some(pc) = intent.prox_confirm_sec {
            self.proximity_cfg.confirm_sec = pc;
            prox_dirty = true;
        }
        if let Some(pf) = intent.prox_fast_switch_db {
            self.proximity_cfg.fast_switch_db = pf;
            prox_dirty = true;
        }
        if prox_dirty {
            self.proximity_cfg = self.proximity_cfg.sanitized();
        }
        if let Some(mq) = intent.mac_combobox_query {
            self.mac_combobox_query = CompactString::from(mq.trim());
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct ViewportIntent {
    pub scope: Option<String>,
    pub scopes: Option<Vec<String>>,
    pub active_tab: Option<InspectorTab>,
    pub search_query: Option<String>,
    pub unique_page: Option<u32>,
    pub drop_reason_filter: Option<i16>,
    pub toggle_mac: Option<String>,
    pub toggle_ibeacon: Option<String>,
    pub toggle_frame: Option<String>,
    pub toggle_raw: Option<String>,
    pub rssi_mac: Option<String>,
    pub rssi_window_sec: Option<u8>,
    pub prox_window_sec: Option<u8>,
    pub prox_hysteresis_db: Option<f32>,
    pub prox_confirm_sec: Option<u8>,
    pub prox_fast_switch_db: Option<f32>,
    pub mac_combobox_query: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TelemetryDeltaPayload {
    pub kind: &'static str,
    pub fragments: HashMap<&'static str, String>,
    pub perf_60s: Vec<PerfPoint>,
    pub rssi_series: Option<RssiChartSeriesPayload>,
    pub proximity_series: Option<ProximitySeriesPayload>,
    pub active_scope: String,
    pub active_tab: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct DropCategoryCell {
    pub code: u8,
    pub label: &'static str,
    pub count: u64,
    pub active: bool,
}

pub struct SsrPartialEngine {
    env: Environment<'static>,
    hasher: RandomState,
}

impl SsrPartialEngine {
    pub fn new(views_dir: impl AsRef<Path>) -> Self {
        let mut env = Environment::new();
        let embedded_partials: [(&str, &str); 11] = [
            (
                "partials/analytics_strip.html",
                include_str!("../../resources/views/partials/analytics_strip.html"),
            ),
            (
                "partials/command_bar_status.html",
                include_str!("../../resources/views/partials/command_bar_status.html"),
            ),
            (
                "partials/dropped_panel.html",
                include_str!("../../resources/views/partials/dropped_panel.html"),
            ),
            (
                "partials/fifo_rows.html",
                include_str!("../../resources/views/partials/fifo_rows.html"),
            ),
            (
                "partials/gateways_matrix.html",
                include_str!("../../resources/views/partials/gateways_matrix.html"),
            ),
            (
                "partials/icon_sprite.html",
                include_str!("../../resources/views/partials/icon_sprite.html"),
            ),
            (
                "partials/kpi_grid.html",
                include_str!("../../resources/views/partials/kpi_grid.html"),
            ),
            (
                "partials/mac_options.html",
                include_str!("../../resources/views/partials/mac_options.html"),
            ),
            (
                "partials/raw44_drawer.html",
                include_str!("../../resources/views/partials/raw44_drawer.html"),
            ),
            (
                "partials/unique_cards.html",
                include_str!("../../resources/views/partials/unique_cards.html"),
            ),
            (
                "partials/unique_ibeacons.html",
                include_str!("../../resources/views/partials/unique_ibeacons.html"),
            ),
        ];
        for (name, src) in embedded_partials {
            let _ = env.add_template(name, src);
        }
        let disk_loader = path_loader(views_dir);
        env.set_loader(move |name| {
            if let Some((_, src)) = embedded_partials.iter().find(|(n, _)| *n == name) {
                return Ok(Some((*src).to_owned()));
            }
            disk_loader(name)
        });
        env.set_auto_escape_callback(|name| {
            if name.ends_with(".html") {
                AutoEscape::Html
            } else {
                AutoEscape::None
            }
        });
        env.add_filter("format_num", format_thousands);
        Self {
            env,
            hasher: RandomState::new(),
        }
    }

    pub fn render_initial_sections(
        &self,
        sub: &ViewportSubscription,
        fleet: &GatewayFleet,
        registry: &BeaconRegistry,
        aggregator: &TelemetryAggregator,
        supervisor: &MqttSupervisor,
    ) -> HashMap<&'static str, String> {
        let mut dummy_hashes = HashMap::new();
        self.render_delta(
            sub,
            fleet,
            registry,
            aggregator,
            supervisor,
            &mut dummy_hashes,
        )
        .fragments
    }

    pub fn render_delta(
        &self,
        sub: &ViewportSubscription,
        fleet: &GatewayFleet,
        registry: &BeaconRegistry,
        aggregator: &TelemetryAggregator,
        supervisor: &MqttSupervisor,
        prev_hashes: &mut HashMap<&'static str, u64>,
    ) -> TelemetryDeltaPayload {
        let now_ms = current_epoch_ms();
        let scope_ref = sub.scopes.as_slice();
        let selected_scopes: Vec<String> = scope_ref
            .iter()
            .map(|k| k.composite().to_string())
            .collect();
        let active_scope = if selected_scopes.is_empty() {
            String::from("all")
        } else {
            selected_scopes.join(",")
        };

        let mut fragments = HashMap::new();
        let gateways = fleet.list_summaries(now_ms);
        let kpi = aggregator.kpi_snapshot(fleet, registry, scope_ref, now_ms);
        let scope_summary = match selected_scopes.as_slice() {
            [] => format!(
                "All Gateways ({}/{})",
                kpi.active_gateways, kpi.total_gateways
            ),
            [single] => gateways
                .iter()
                .find(|g| &g.key == single)
                .map(|g| g.display_name.clone())
                .unwrap_or_else(|| single.clone()),
            many => format!("{} Gateways", many.len()),
        };

        let broker_connected = aggregator.is_broker_connected();
        let broker_label = aggregator.broker_label();
        let prefixes_label = supervisor.current_prefixes_label();
        let fleet_online = fleet.count_online();
        let fleet_total = fleet.count_total();
        let cmd_struct_hash = self.hasher.hash_one((
            broker_connected,
            &broker_label,
            &prefixes_label,
            &active_scope,
            fleet_online,
            fleet_total,
            gateways.len(),
        ));
        let cmd_interval_ms = if gateways.len() > 50 { 5_000 } else { 3_000 };
        let cmd_bucket = now_ms / cmd_interval_ms;
        let cmd_due = prev_hashes.get("command_bar_status").is_none()
            || prev_hashes.get("cmd_bar_struct").copied() != Some(cmd_struct_hash)
            || prev_hashes.get("cmd_bar_bucket").copied() != Some(cmd_bucket);

        if cmd_due {
            prev_hashes.insert("cmd_bar_struct", cmd_struct_hash);
            prev_hashes.insert("cmd_bar_bucket", cmd_bucket);
            let cmd_html = self.render_tpl(
                "partials/command_bar_status.html",
                minijinja::context! {
                    broker_connected => broker_connected,
                    broker_label => &broker_label,
                    prefixes_label => &prefixes_label,
                    active_scope => &active_scope,
                    selected_scopes => &selected_scopes,
                    scope_summary => &scope_summary,
                    gateways => &gateways,
                    online_count => fleet_online,
                    total_gateways => fleet_total,
                },
            );
            self.insert_if_changed("command_bar_status", cmd_html, prev_hashes, &mut fragments);
        }

        let kpi_html = self.render_tpl(
            "partials/kpi_grid.html",
            minijinja::context! {
                kpi => &kpi,
                active_scope => &active_scope,
                broker_connected => aggregator.is_broker_connected(),
                broker_label => aggregator.broker_label(),
            },
        );
        self.insert_if_changed("kpi_grid", kpi_html, prev_hashes, &mut fragments);

        let analytics = registry.analytics_snapshot(scope_ref, &gateways, now_ms);
        let analytics_html = self.render_tpl(
            "partials/analytics_strip.html",
            minijinja::context! {
                analytics => &analytics,
            },
        );
        self.insert_if_changed(
            "analytics_strip",
            analytics_html,
            prev_hashes,
            &mut fragments,
        );

        let inspector_html =
            self.render_inspector(sub, fleet, registry, &gateways, &active_scope, now_ms);
        self.insert_if_changed(
            "inspector_body",
            inspector_html,
            prev_hashes,
            &mut fragments,
        );

        let mac_opts = registry.list_mac_options(scope_ref, sub.mac_combobox_query.as_str());
        let selected_mac_str = sub
            .rssi_mac
            .map(|m| m.to_string())
            .or_else(|| mac_opts.first().map(|(m, _, _)| m.clone()))
            .unwrap_or_default();

        let mac_html = self.render_tpl(
            "partials/mac_options.html",
            minijinja::context! {
                options => &mac_opts,
                selected_mac => &selected_mac_str,
            },
        );
        self.insert_if_changed("mac_options", mac_html, prev_hashes, &mut fragments);

        let target_rssi_mac = sub
            .rssi_mac
            .or_else(|| MacAddress::parse(&selected_mac_str).ok());
        let rssi_series =
            target_rssi_mac.map(|m| registry.build_rssi_series(m, sub.rssi_window_sec, scope_ref));
        let proximity_series = target_rssi_mac
            .map(|m| registry.build_proximity_series(m, scope_ref, sub.proximity_cfg));

        TelemetryDeltaPayload {
            kind: "telemetry_delta",
            fragments,
            perf_60s: aggregator.perf_series(scope_ref),
            rssi_series,
            proximity_series,
            active_scope,
            active_tab: sub.active_tab.as_str(),
        }
    }

    pub fn render_raw44_drawer(
        &self,
        breakdown: &crate::telemetry::frame44::Raw44Breakdown,
    ) -> String {
        self.render_tpl(
            "partials/raw44_drawer.html",
            minijinja::context! { raw => breakdown },
        )
    }

    fn render_inspector(
        &self,
        sub: &ViewportSubscription,
        fleet: &GatewayFleet,
        registry: &BeaconRegistry,
        gateways: &[crate::telemetry::gateway_fleet::GatewaySummaryView],
        active_scope: &str,
        now_ms: u64,
    ) -> String {
        let scope_ref = sub.scopes.as_slice();
        let search = sub.search_query.as_str();
        match sub.active_tab {
            InspectorTab::Fifo => {
                let rows = registry.fifo_snapshot(scope_ref, search, 10);
                self.render_tpl(
                    "partials/fifo_rows.html",
                    minijinja::context! {
                        rows => &rows,
                        active_scope => active_scope,
                        search_query => search,
                    },
                )
            }
            InspectorTab::Unique => {
                let (cards, total_items, current_page, total_pages) =
                    registry.query_unique_page(UniquePageQuery {
                        scope: scope_ref,
                        search,
                        page: sub.unique_page,
                        per_page: 10,
                        expanded_macs: &sub.expanded_macs,
                        expanded_frames: &sub.expanded_frames,
                        raw_open_keys: &sub.raw_open_keys,
                        now_ms,
                    });
                let start_item = if total_items == 0 {
                    0
                } else {
                    usize::from(current_page as u16 - 1) * 10 + 1
                };
                let end_item = (start_item + cards.len().saturating_sub(1)).min(total_items);
                self.render_tpl(
                    "partials/unique_cards.html",
                    minijinja::context! {
                        cards => &cards,
                        total_items => total_items,
                        current_page => current_page,
                        total_pages => total_pages,
                        start_item => start_item,
                        end_item => end_item,
                    },
                )
            }
            InspectorTab::Ibeacon => {
                let (cards, total_items, current_page, total_pages) = registry
                    .query_unique_ibeacon_page(UniqueIbeaconPageQuery {
                        scope: scope_ref,
                        search,
                        page: sub.unique_page,
                        per_page: 10,
                        expanded_keys: &sub.expanded_ibeacons,
                        raw_open_keys: &sub.raw_open_keys,
                        now_ms,
                    });
                let start_item = if total_items == 0 {
                    0
                } else {
                    usize::from(current_page as u16 - 1) * 10 + 1
                };
                let end_item = (start_item + cards.len().saturating_sub(1)).min(total_items);
                self.render_tpl(
                    "partials/unique_ibeacons.html",
                    minijinja::context! {
                        cards => &cards,
                        total_items => total_items,
                        current_page => current_page,
                        total_pages => total_pages,
                        start_item => start_item,
                        end_item => end_item,
                    },
                )
            }
            InspectorTab::Dropped => {
                let counts = if scope_ref.is_empty() {
                    registry.drop_60s_snapshot(now_ms)
                } else {
                    fleet.drop_snapshot(scope_ref, now_ms)
                };
                let categories: Vec<DropCategoryCell> = DropReason::ALL
                    .iter()
                    .map(|r| DropCategoryCell {
                        code: r.code(),
                        label: r.label(),
                        count: counts[r.code() as usize],
                        active: sub.drop_reason_filter == Some(r.code()),
                    })
                    .collect();
                let total_dropped: u64 = counts.iter().sum();
                let rows = registry.dropped_snapshot(scope_ref, sub.drop_reason_filter, search, 10);
                self.render_tpl(
                    "partials/dropped_panel.html",
                    minijinja::context! {
                        categories => &categories,
                        total_dropped => total_dropped,
                        filter_all => sub.drop_reason_filter.is_none(),
                        rows => &rows,
                    },
                )
            }
            InspectorTab::Gateways => {
                let q = search.to_ascii_lowercase();
                let filtered: Vec<_> = gateways
                    .iter()
                    .filter(|g| {
                        q.is_empty()
                            || g.key.to_ascii_lowercase().contains(&q)
                            || g.alias.to_ascii_lowercase().contains(&q)
                            || g.zone.to_ascii_lowercase().contains(&q)
                            || g.model.to_ascii_lowercase().contains(&q)
                    })
                    .cloned()
                    .collect();
                let per_page = 20usize;
                let total_items = filtered.len();
                let total_pages = total_items.div_ceil(per_page).max(1) as u32;
                let current_page = sub.unique_page.clamp(1, total_pages);
                let start_idx = usize::from(current_page as u16 - 1).saturating_mul(per_page);
                let page_rows: Vec<_> = filtered
                    .into_iter()
                    .skip(start_idx)
                    .take(per_page)
                    .collect();
                let start_item = if total_items == 0 { 0 } else { start_idx + 1 };
                let end_item = (start_idx + page_rows.len()).min(total_items);
                self.render_tpl(
                    "partials/gateways_matrix.html",
                    minijinja::context! {
                        gateways => &page_rows,
                        active_scope => active_scope,
                        is_admin => sub.is_admin,
                        total_items => total_items,
                        current_page => current_page,
                        total_pages => total_pages,
                        start_item => start_item,
                        end_item => end_item,
                    },
                )
            }
        }
    }

    fn render_tpl(&self, name: &str, ctx: minijinja::Value) -> String {
        let Ok(tpl) = self.env.get_template(name) else {
            return String::new();
        };
        tpl.render(ctx).unwrap_or_default()
    }

    fn insert_if_changed(
        &self,
        key: &'static str,
        html: String,
        prev_hashes: &mut HashMap<&'static str, u64>,
        out: &mut HashMap<&'static str, String>,
    ) {
        let digest = self.hasher.hash_one(&html);
        if prev_hashes.get(key).copied() != Some(digest) {
            prev_hashes.insert(key, digest);
            out.insert(key, html);
        }
    }
}

pub fn parse_scope_key(raw: &str) -> Option<GatewayKey> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") {
        return None;
    }
    let (p_raw, g_raw) = trimmed.split_once('/')?;
    let p = TopicPrefix::parse(p_raw).ok()?;
    let g = GatewayId::parse(g_raw).ok()?;
    Some(GatewayKey::new(p, g))
}

pub fn parse_scope_keys(raw: &str) -> Vec<GatewayKey> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") {
        return Vec::new();
    }
    let mut keys: Vec<GatewayKey> = trimmed.split(',').filter_map(parse_scope_key).collect();
    keys.sort();
    keys.dedup();
    keys
}

pub fn format_thousands(val: u64) -> String {
    let s = val.to_string();
    let mut out = String::with_capacity(s.len() + 4);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}
