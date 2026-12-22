use crate::http::handlers;
use laravel::auth::{Authenticate, RedirectIfAuthenticated};
use laravel::routing::Router;

pub fn routes(route: &mut Router) {
    route.middleware(RedirectIfAuthenticated).group(|guest| {
        guest.get("/login", handlers::auth::login_page);
        guest.post("/login", handlers::auth::login);
    });

    route.middleware(Authenticate).group(|auth| {
        auth.post("/logout", handlers::auth::logout);
        auth.get("/", handlers::dashboard::index);
        auth.get("/ws/telemetry", handlers::ws::telemetry);

        auth.get("/reader", handlers::reader::index);
        auth.get("/ws/reader-telemetry", handlers::reader::ws);
        auth.post("/reader/filters/apply", handlers::reader::apply_filters);
        auth.post("/reader/filters/reset", handlers::reader::reset);
        auth.get("/reader/export/beacons.csv", handlers::reader::export_csv);
        auth.get("/reader/export/beacons.xlsx", handlers::reader::export_xlsx);
        auth.get(
            "/reader/export/rssi.xlsx",
            handlers::reader::export_rssi_xlsx,
        );

        auth.get("/brokers", handlers::brokers::index);
        auth.post("/brokers", handlers::brokers::store);
        auth.post("/brokers/{id}/activate", handlers::brokers::activate);
        auth.post("/brokers/{id}/test", handlers::brokers::test_connection);
        auth.post("/brokers/{id}/delete", handlers::brokers::destroy);

        auth.post(
            "/gateways/{prefix}/{gateway_id}/command",
            handlers::gateways::command,
        );
        auth.post("/gateways/{id}/alias", handlers::gateways::update_alias);

        auth.post("/filters/apply", handlers::filters::apply);
        auth.post("/filters/presets", handlers::filters::save_preset);
        auth.post("/filters/reset", handlers::filters::reset);

        auth.get("/export/beacons.csv", handlers::exports::csv);
        auth.get("/export/beacons.xlsx", handlers::exports::xlsx);
        auth.get("/export/rssi.xlsx", handlers::exports::rssi_xlsx);

        auth.get("/audit", handlers::audit::index);
    });
}
