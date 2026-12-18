use crate::app::TelemetryRuntime;
use crate::models::{FilterPreset, User};
use crate::telemetry::ssr_renderer::ViewportSubscription;
use laravel::auth::Authenticated;
use laravel::container::Inject;
use laravel::prelude::*;
use laravel::view::{View, view};
use std::sync::Arc;

#[laravel::auth::page(home)]
pub async fn index(
    Authenticated(user): Authenticated<User>,
    runtime: Inject<Arc<TelemetryRuntime>>,
) -> laravel::Result<View> {
    let is_admin = user.role.is_admin();
    let mut sub = ViewportSubscription::new(is_admin);
    sub.sync_pinned_mac(&runtime.registry);
    let fragments = runtime.ssr.render_initial_sections(
        &sub,
        &runtime.fleet,
        &runtime.registry,
        &runtime.aggregator,
        &runtime.supervisor,
    );
    let rules = runtime.filter_rules.read().clone();
    let presets = FilterPreset::query()
        .oldest(FilterPreset::id)
        .limit(25)
        .get()
        .await
        .unwrap_or_default();

    let cmd_status = fragments
        .get("command_bar_status")
        .cloned()
        .unwrap_or_default();
    let kpi_grid = fragments.get("kpi_grid").cloned().unwrap_or_default();
    let analytics_strip = fragments
        .get("analytics_strip")
        .cloned()
        .unwrap_or_default();
    let inspector_body = fragments.get("inspector_body").cloned().unwrap_or_default();
    let mac_options = fragments.get("mac_options").cloned().unwrap_or_default();
    let initial_perf = serde_json::to_string(&runtime.aggregator.perf_series(None))
        .unwrap_or_else(|_| "[]".to_owned());

    let majors_csv = rules
        .majors
        .iter()
        .map(|m| m.to_string())
        .collect::<Vec<_>>()
        .join(",");

    Ok(view(
        "dashboard.index",
        data! {
            page_title => "Overview",
            active_nav => "overview",
            user_name => &user.name,
            user_email => &user.email,
            user_role => user.role.as_str(),
            is_admin => is_admin,
            cmd_status => cmd_status,
            kpi_grid => kpi_grid,
            analytics_strip => analytics_strip,
            inspector_body => inspector_body,
            mac_options => mac_options,
            initial_perf => initial_perf,
            filter_rssi_min => rules.rssi_min,
            filter_uuid => &rules.uuid,
            filter_majors => majors_csv,
            filter_reject_unknown => rules.reject_unknown,
            filter_max_drift => rules.max_drift_sec,
            presets => presets,
        },
    ))
}
