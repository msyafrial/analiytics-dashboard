use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("gateways", |table| {
            table.id();
            table
                .foreign_id("mqtt_broker_id")
                .constrained()
                .cascade_on_delete();
            table.string("topic_prefix").length(24);
            table.string("device_id").length(32);
            table.string("alias").length(64).default("");
            table.string("zone").length(64).default("");
            table.string("model").length(64).nullable();
            table.string("uplink_mode").length(24).nullable();
            table.string("ip_wlan").length(45).nullable();
            table.string("ip_eth").length(45).nullable();
            table.string("firm_ver").length(32).nullable();
            table.string("ui_ver").length(32).nullable();
            table.string("dev_ver").length(32).nullable();
            table.string("status").length(16).default("online");
            table.timestamp("last_heartbeat_at").nullable();
            table.text("gateway_admin_user_enc").nullable();
            table.text("gateway_admin_pass_enc").nullable();
            table.big_integer("last_cmd_seq").default(0);
            table.timestamps();

            table.unique(["mqtt_broker_id", "topic_prefix", "device_id"]);
        })
        .await
}

