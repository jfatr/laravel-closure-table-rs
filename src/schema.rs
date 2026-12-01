//! Migrations for a tree: the node columns and the closure table.

use laravel::db::AnyTransaction;
use laravel::db::schema::Blueprint;

/// The migration that [`create_tree_tables`] expects, ready to copy into `database/migrations`
/// (as the PHP package's `closuretable:make` writes it). Replace `{{ table }}` and
/// `{{ closure }}`.
pub const MIGRATION_STUB: &str = include_str!("../stubs/migration.stub");

/// Add a tree's node columns to the table `table` is building: a nullable `parent_id` that
/// references `nodes` (the table itself) and deletes the subtree with its root, and a `position`
/// among siblings, starting at 0.
///
/// ```no_run
/// # async fn migrate(tx: &mut laravel::db::AnyTransaction<'_>) -> laravel::Result<()> {
/// tx.schema()
///     .create("categories", |table| {
///         table.id();
///         table.string("name");
///         laravel_closure_table::node_columns(table, "categories");
///     })
///     .await
/// # }
/// ```
pub fn node_columns(table: &mut Blueprint, nodes: &str) {
    table
        .foreign_id("parent_id")
        .nullable()
        .references(nodes)
        .cascade_on_delete();
    table.integer("position").default(0);
    table.index(["parent_id", "position"]);
}

/// Create the closure table `closure` for the nodes of `nodes`: one row per ancestor and
/// descendant pair, including each node with itself at depth 0.
///
/// Both columns reference the node table and cascade its deletes, so removing a node removes its
/// paths, as the PHP package's migration does.
///
/// # Errors
///
/// Fails when the table can't be created.
pub async fn create_closure_table(
    tx: &mut AnyTransaction<'_>,
    closure: &str,
    nodes: &str,
) -> laravel::Result<()> {
    let nodes = nodes.to_owned();
    tx.schema()
        .create(closure, move |table| {
            table.id();
            table
                .foreign_id("ancestor")
                .references(nodes.clone())
                .cascade_on_delete();
            table
                .foreign_id("descendant")
                .references(nodes)
                .cascade_on_delete();
            table.integer("depth").unsigned();
            table.unique(["ancestor", "descendant"]);
            table.index(["descendant", "depth"]);
        })
        .await
}

/// Create a node table and its closure table in one migration, as [`MIGRATION_STUB`] does.
/// `columns` adds the model's own columns; the key, `parent_id` and `position` are added for
/// you.
///
/// ```no_run
/// // database/migrations/2026_12_01_000000_create_categories_table.rs
/// pub async fn migrate(tx: &mut laravel::db::AnyTransaction<'_>) -> laravel::Result<()> {
///     laravel_closure_table::create_tree_tables(tx, "categories", "category_closure", |table| {
///         table.string("name");
///     })
///     .await
/// }
/// ```
///
/// # Errors
///
/// Fails when a table can't be created.
pub async fn create_tree_tables(
    tx: &mut AnyTransaction<'_>,
    nodes: &str,
    closure: &str,
    columns: impl FnOnce(&mut Blueprint),
) -> laravel::Result<()> {
    let table_name = nodes.to_owned();
    tx.schema()
        .create(nodes, move |table| {
            table.id();
            columns(table);
            node_columns(table, &table_name);
        })
        .await?;
    create_closure_table(tx, closure, nodes).await
}
