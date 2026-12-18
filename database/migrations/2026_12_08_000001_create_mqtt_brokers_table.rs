use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("mqtt_brokers", |table| {
            table.id();
            table.string("name").length(120);
            table.string("scheme").length(16).default("mqtt");
            table.string("host").length(255);
            table.integer("port").default(1883);
            table.jsonb("topic_prefixes");
            table.string("username").length(128).nullable();
            table.text("password_enc").nullable();
            table.boolean("tls_verify").default(true);
            table.text("ca_cert_pem_enc").nullable();
            table.text("client_cert_pem_enc").nullable();
            table.text("client_key_pem_enc").nullable();
            table.integer("keepalive_sec").default(30);
            table.boolean("is_active").default(false);
            table.timestamp("last_connected_at").nullable();
            table.timestamps();
        })
        .await
}

