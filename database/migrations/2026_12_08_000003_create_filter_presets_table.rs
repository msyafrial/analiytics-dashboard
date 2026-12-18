use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("filter_presets", |table| {
            table.id();
            table.string("name").length(96);
            table.string("scope_gateway_key").length(64).nullable();
            table.jsonb("rules");
            table.boolean("is_default").default(false);
            table
                .foreign_id("created_by")
                .nullable()
                .references("users")
                .null_on_delete();
            table.timestamps();
        })
        .await
}

