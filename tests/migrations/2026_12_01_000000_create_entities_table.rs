pub async fn migrate(tx: &mut laravel::db::AnyTransaction<'_>) -> laravel::Result<()> {
    laravel_closure_table::create_tree_tables(tx, "entities", "entities_closure", |table| {
        table.string("title");
        // The crate never stores a negative position: a create that carried one to the insert
        // would fail here.
        table.check(
            "entities_position_not_negative",
            laravel::db::col("position").ge(0),
        );
        // A stand-in for an application rule such as "only folders may be roots": a node titled
        // `Leaf…` never becomes a root, so a delete that cleared `parent_id` would fail here.
        table.check(
            "entities_leaves_have_parents",
            laravel::db::col("parent_id").is_not_null()
                | !laravel::db::col("title").like("Leaf%"),
        );
    })
    .await
}
