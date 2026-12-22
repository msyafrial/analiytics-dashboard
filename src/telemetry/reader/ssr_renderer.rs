use crate::telemetry::aggregator::{PerfPoint, TelemetryAggregator};
use crate::telemetry::gateway_fleet::current_epoch_ms;
use crate::telemetry::proximity::{ProximityConfig, ProximitySeriesPayload};
use crate::telemetry::reader::aggregator::ReaderAggregator;
use crate::telemetry::reader::fleet::ReaderFleet;
use crate::telemetry::reader::registry::{
    READER_DROP_REASONS, ReaderBeaconKey, ReaderBeaconRegistry, ReaderUniqueQuery,
    reader_drop_label,
};
use crate::telemetry::registry::RssiChartSeriesPayload;
use crate::telemetry::ssr_renderer::{DropCategoryCell, format_thousands};
use ahash::RandomState;
use compact_str::CompactString;
use minijinja::{AutoEscape, Environment, path_loader};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReaderInspectorTab {
    Fifo,
    Unique,
    Dropped,
    Readers,
}

impl ReaderInspectorTab {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fifo => "fifo",
            Self::Unique => "unique",
            Self::Dropped => "dropped",
            Self::Readers => "readers",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ReaderViewportSubscription {
    pub scope: Option<CompactString>,
    pub active_tab: ReaderInspectorTab,
    pub search_query: CompactString,
    pub unique_page: u32,
    pub drop_reason_filter: Option<u8>,
    pub expanded_keys: HashSet<ReaderBeaconKey>,
    pub chart_key: Option<ReaderBeaconKey>,
    pub chart_user_cleared: bool,
    pub rssi_window_sec: u8,
    pub rssi_overlay_all: bool,
    pub proximity_cfg: ProximityConfig,
    pub combobox_query: CompactString,
}

impl Default for ReaderViewportSubscription {
    fn default() -> Self {
        Self::new()
    }
}

impl ReaderViewportSubscription {
    pub fn new() -> Self {
        Self {
            scope: None,
            active_tab: ReaderInspectorTab::Unique,
            search_query: CompactString::const_new(""),
            unique_page: 1,
            drop_reason_filter: None,
            expanded_keys: HashSet::new(),
            chart_key: None,
            chart_user_cleared: false,
            rssi_window_sec: 60,
            rssi_overlay_all: true,
            proximity_cfg: ProximityConfig::default(),
            combobox_query: CompactString::const_new(""),
        }
    }

    pub fn sync_pinned_beacon(&mut self, registry: &ReaderBeaconRegistry) {
        let scope_ref = self.scope.as_deref();
        if let Some(key) = self.chart_key
            && !registry.contains_key_in_scope(key, scope_ref)
        {
            self.chart_key = None;
        }
        if self.chart_key.is_none() && !self.chart_user_cleared {
            self.chart_key = registry.first_key_in_scope(scope_ref);
        }
    }

    pub fn apply_intent(&mut self, intent: ReaderViewportIntent) {
        if let Some(scope_raw) = intent.scope {
            self.scope = parse_reader_scope(&scope_raw);
            self.unique_page = 1;
            self.chart_user_cleared = false;
        }
        if let Some(tab) = intent.active_tab {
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
        if let Some(key_str) = intent.toggle_beacon
            && let Some(key) = ReaderBeaconKey::parse(&key_str)
            && !self.expanded_keys.remove(&key)
        {
            self.expanded_keys.insert(key);
        }
        if let Some(key_str) = intent.rssi_mac {
            if key_str.trim().is_empty() {
                self.chart_key = None;
                self.chart_user_cleared = true;
            } else if let Some(key) = ReaderBeaconKey::parse(&key_str) {
                self.chart_key = Some(key);
                self.chart_user_cleared = false;
            }
        }
        if let Some(win) = intent.rssi_window_sec {
            self.rssi_window_sec = if win <= 10 { 10 } else { 60 };
        }
        if let Some(overlay) = intent.rssi_overlay_all {
            self.rssi_overlay_all = overlay;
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
            self.combobox_query = CompactString::from(mq.trim());
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct ReaderViewportIntent {
    pub scope: Option<String>,
    pub active_tab: Option<ReaderInspectorTab>,
    pub search_query: Option<String>,
    pub unique_page: Option<u32>,
    pub drop_reason_filter: Option<i16>,
    pub toggle_beacon: Option<String>,
    pub rssi_mac: Option<String>,
    pub rssi_window_sec: Option<u8>,
    pub rssi_overlay_all: Option<bool>,
    pub prox_window_sec: Option<u8>,
    pub prox_hysteresis_db: Option<f32>,
    pub prox_confirm_sec: Option<u8>,
    pub prox_fast_switch_db: Option<f32>,
    pub mac_combobox_query: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReaderDeltaPayload {
    pub kind: &'static str,
    pub fragments: HashMap<&'static str, String>,
    pub perf_60s: Vec<PerfPoint>,
    pub rssi_series: Option<RssiChartSeriesPayload>,
    pub proximity_series: Option<ProximitySeriesPayload>,
    pub active_scope: String,
    pub active_tab: &'static str,
}

pub struct ReaderSsrEngine {
    env: Environment<'static>,
    hasher: RandomState,
    topics_label: String,
}

impl ReaderSsrEngine {
    pub fn new(views_dir: impl AsRef<Path>, topics_label: String) -> Self {
        let mut env = Environment::new();
        let embedded_partials: [(&str, &str); 8] = [
            (
                "partials/analytics_strip.html",
                include_str!("../../../resources/views/partials/analytics_strip.html"),
            ),
            (
                "partials/reader_command_bar_status.html",
                include_str!("../../../resources/views/partials/reader_command_bar_status.html"),
            ),
            (
                "partials/reader_kpi_grid.html",
                include_str!("../../../resources/views/partials/reader_kpi_grid.html"),
            ),
            (
                "partials/reader_fifo_rows.html",
                include_str!("../../../resources/views/partials/reader_fifo_rows.html"),
            ),
            (
                "partials/reader_unique_cards.html",
                include_str!("../../../resources/views/partials/reader_unique_cards.html"),
            ),
            (
                "partials/reader_dropped_panel.html",
                include_str!("../../../resources/views/partials/reader_dropped_panel.html"),
            ),
            (
                "partials/reader_fleet_matrix.html",
                include_str!("../../../resources/views/partials/reader_fleet_matrix.html"),
            ),
            (
                "partials/reader_beacon_options.html",
                include_str!("../../../resources/views/partials/reader_beacon_options.html"),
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
            topics_label,
        }
    }

    pub fn render_initial_sections(
        &self,
        sub: &ReaderViewportSubscription,
        fleet: &ReaderFleet,
        registry: &ReaderBeaconRegistry,
        aggregator: &ReaderAggregator,
        broker_agg: &TelemetryAggregator,
    ) -> HashMap<&'static str, String> {
        let mut dummy_hashes = HashMap::new();
        self.render_delta(
            sub,
            fleet,
            registry,
            aggregator,
            broker_agg,
            &mut dummy_hashes,
        )
        .fragments
    }

    pub fn render_delta(
        &self,
        sub: &ReaderViewportSubscription,
        fleet: &ReaderFleet,
        registry: &ReaderBeaconRegistry,
        aggregator: &ReaderAggregator,
        broker_agg: &TelemetryAggregator,
        prev_hashes: &mut HashMap<&'static str, u64>,
    ) -> ReaderDeltaPayload {
        let now_ms = current_epoch_ms();
        let scope_ref = sub.scope.as_deref();
        let active_scope = scope_ref.unwrap_or("all").to_owned();

        let mut fragments = HashMap::new();
        let readers = fleet.list_summaries(now_ms);
        let kpi = aggregator.kpi_snapshot(fleet, registry, broker_agg, scope_ref, now_ms);

        let cmd_html = self.render_tpl(
            "partials/reader_command_bar_status.html",
            minijinja::context! {
                broker_connected => broker_agg.is_broker_connected(),
                broker_label => broker_agg.broker_label(),
                topics_label => &self.topics_label,
                active_scope => &active_scope,
                readers => &readers,
                online_count => kpi.active_readers,
                total_readers => kpi.total_readers,
            },
        );
        self.insert_if_changed("command_bar_status", cmd_html, prev_hashes, &mut fragments);

        let kpi_html = self.render_tpl(
            "partials/reader_kpi_grid.html",
            minijinja::context! {
                kpi => &kpi,
                active_scope => &active_scope,
                broker_connected => broker_agg.is_broker_connected(),
                broker_label => broker_agg.broker_label(),
            },
        );
        self.insert_if_changed("kpi_grid", kpi_html, prev_hashes, &mut fragments);

        let analytics = registry.analytics_snapshot(scope_ref, &readers, now_ms);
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
            self.render_inspector(sub, fleet, registry, &readers, &active_scope, now_ms);
        self.insert_if_changed(
            "inspector_body",
            inspector_html,
            prev_hashes,
            &mut fragments,
        );

        let opts = registry.list_beacon_options(scope_ref, sub.combobox_query.as_str());
        let selected_str = sub
            .chart_key
            .map(|k| k.to_string())
            .or_else(|| opts.first().map(|(k, _, _)| k.clone()))
            .unwrap_or_default();

        let opts_html = self.render_tpl(
            "partials/reader_beacon_options.html",
            minijinja::context! {
                options => &opts,
                selected_mac => &selected_str,
            },
        );
        self.insert_if_changed("mac_options", opts_html, prev_hashes, &mut fragments);

        let target_key = sub
            .chart_key
            .or_else(|| ReaderBeaconKey::parse(&selected_str));
        let rssi_series = target_key.map(|k| {
            registry.build_rssi_series(k, sub.rssi_window_sec, scope_ref, sub.rssi_overlay_all)
        });
        let proximity_series = target_key.map(|k| {
            registry.build_proximity_series(k, scope_ref, sub.rssi_overlay_all, sub.proximity_cfg)
        });

        ReaderDeltaPayload {
            kind: "telemetry_delta",
            fragments,
            perf_60s: aggregator.perf_series(scope_ref),
            rssi_series,
            proximity_series,
            active_scope,
            active_tab: sub.active_tab.as_str(),
        }
    }

    fn render_inspector(
        &self,
        sub: &ReaderViewportSubscription,
        fleet: &ReaderFleet,
        registry: &ReaderBeaconRegistry,
        readers: &[crate::telemetry::reader::fleet::ReaderSummaryView],
        active_scope: &str,
        now_ms: u64,
    ) -> String {
        let scope_ref = sub.scope.as_deref();
        let search = sub.search_query.as_str();
        match sub.active_tab {
            ReaderInspectorTab::Fifo => {
                let rows = registry.fifo_snapshot(scope_ref, search, 10);
                self.render_tpl(
                    "partials/reader_fifo_rows.html",
                    minijinja::context! { rows => &rows },
                )
            }
            ReaderInspectorTab::Unique => {
                let (cards, total_items, current_page, total_pages) =
                    registry.query_unique_page(ReaderUniqueQuery {
                        scope: scope_ref,
                        search,
                        page: sub.unique_page,
                        per_page: 10,
                        expanded_keys: &sub.expanded_keys,
                        now_ms,
                    });
                let start_item = if total_items == 0 {
                    0
                } else {
                    usize::from(current_page as u16 - 1) * 10 + 1
                };
                let end_item = (start_item + cards.len().saturating_sub(1)).min(total_items);
                self.render_tpl(
                    "partials/reader_unique_cards.html",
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
            ReaderInspectorTab::Dropped => {
                let counts = match scope_ref {
                    Some(_) => fleet.drop_snapshot(scope_ref, now_ms),
                    None => registry.drop_60s_snapshot(now_ms),
                };
                let categories: Vec<DropCategoryCell> = READER_DROP_REASONS
                    .iter()
                    .map(|r| DropCategoryCell {
                        code: r.code(),
                        label: reader_drop_label(*r),
                        count: counts[r.code() as usize],
                        active: sub.drop_reason_filter == Some(r.code()),
                    })
                    .collect();
                let total_dropped: u64 = counts.iter().sum();
                let rows = registry.dropped_snapshot(scope_ref, sub.drop_reason_filter, search, 10);
                self.render_tpl(
                    "partials/reader_dropped_panel.html",
                    minijinja::context! {
                        categories => &categories,
                        total_dropped => total_dropped,
                        filter_all => sub.drop_reason_filter.is_none(),
                        rows => &rows,
                    },
                )
            }
            ReaderInspectorTab::Readers => {
                let q = search.to_ascii_lowercase();
                let filtered: Vec<_> = readers
                    .iter()
                    .filter(|r| q.is_empty() || r.reader_code.to_ascii_lowercase().contains(&q))
                    .cloned()
                    .collect();
                self.render_tpl(
                    "partials/reader_fleet_matrix.html",
                    minijinja::context! {
                        readers => &filtered,
                        active_scope => active_scope,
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

pub fn parse_reader_scope(raw: &str) -> Option<CompactString> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed == "all" {
        return None;
    }
    if trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Some(CompactString::from(trimmed))
    } else {
        None
    }
}
