use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("projects", |table| {
            table.id();
            table.string("name");
            table.string("path").unique();
            table.string("language");
            table.text("scratch").nullable();
            table.timestamps();
        })
        .await
}
