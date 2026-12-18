use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("audit_logs", |table| {
            table.id();
            table
                .foreign_id("user_id")
                .nullable()
                .references("users")
                .null_on_delete();
            table.string("action").length(64);
            table.string("target_type").length(64);
            table.string("target_id").length(128);
            table.jsonb("metadata");
            table.string("ip_address").length(64).nullable();
            table.string("user_agent").length(255).nullable();
            table.timestamp("created_at");

            table.index(["action", "created_at"]);
        })
        .await
}

