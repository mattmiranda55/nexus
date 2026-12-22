use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("settings", |table| {
            table.id();
            table.foreign_id("active_project_id").nullable().references("projects").null_on_delete();
            table.string("theme").default("dark");
            table.string("editor").default("vscode");
            table.string("php_path").nullable();
            table.boolean("notify_errors").default(true);
            table.boolean("notify_mail").default(true);
            table.string("mail_url").nullable();
            table.string("mail_pin").nullable();
            table.string("mailpit_mode").default("off");
            table.boolean("side_by_side").default(false);
            table.timestamps();
        })
        .await
}
