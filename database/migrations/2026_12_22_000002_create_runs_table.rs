use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("runs", |table| {
            table.id();
            table.foreign_id("project_id").constrained().cascade_on_delete();
            table.text("code");
            table.boolean("ok");
            table.integer("duration_ms");
            table.timestamps();

            table.index(["project_id", "id"]);
        })
        .await
}
