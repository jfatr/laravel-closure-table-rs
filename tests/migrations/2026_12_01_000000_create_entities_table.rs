pub async fn migrate(tx: &mut laravel::db::AnyTransaction<'_>) -> laravel::Result<()> {
    laravel_closure_table::create_tree_tables(tx, "entities", "entities_closure", |table| {
        table.string("title");
    })
    .await
}
