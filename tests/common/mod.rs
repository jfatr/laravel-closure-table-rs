#![allow(dead_code, missing_docs)]

use laravel::Application;
use laravel::db::{self, col};
use laravel::model::{BelongsTo, Column, HasMany, model};
use laravel_closure_table::ClosureTable;
use std::collections::{BTreeMap, BTreeSet};

#[model]
#[derive(PartialEq)]
pub struct Entity {
    pub id: i64,
    pub title: String,
    pub parent_id: Option<i64>,
    #[default]
    pub position: i64,
    /// The framework's own relation covers the parent: no crate method needed.
    #[belongs_to(foreign_key = "parent_id")]
    pub parent: BelongsTo<Option<Entity>>,
    /// A native relation on the parent column, which a create can write through.
    #[has_many(foreign_key = "parent_id")]
    pub kids: HasMany<Entity>,
}

impl ClosureTable for Entity {
    const CLOSURE_TABLE: &'static str = "entities_closure";
    const PARENT_ID: Column<Self, Option<i64>> = Entity::parent_id;
    const POSITION: Column<Self, i64> = Entity::position;
}

db::migrations!(pub fn migrations = "tests/migrations");

/// An application with the PHP package's fixture tree:
///
/// ```text
/// 1 2 3 4 5 6 7 8      roots at positions 0..=7
/// 9 > 10 > 11 > 12     9 is the root at position 8
/// 9 > 13, 9 > 14, 9 > 15
/// ```
///
/// It runs on PostgreSQL when `POSTGRES_URL` is set, else on MySQL when `MYSQL_URL` is set, else
/// on in-memory SQLite. A server run needs the driver's feature and `--test-threads=1`.
pub fn app() -> Application {
    configure().seed(seed).create()
}

/// An application with empty tables, on the same database as [`app`].
pub fn empty_app() -> Application {
    configure().create()
}

fn configure() -> laravel::foundation::ApplicationBuilder {
    let (connection, url) = if let Ok(url) = std::env::var("POSTGRES_URL") {
        ("pgsql", url)
    } else if let Ok(url) = std::env::var("MYSQL_URL") {
        ("mysql", url)
    } else {
        ("sqlite", "sqlite::memory:".to_owned())
    };
    Application::configure()
        .for_testing("./")
        .with_env("DB_CONNECTION", connection)
        .with_env("DATABASE_URL", url)
        .with_migrations(migrations())
        .refresh_database()
}

async fn seed() -> laravel::Result<()> {
    // Explicit ids: on PostgreSQL and MySQL the database outlives each test, and its
    // auto-increment keeps counting, so generated ids would drift from the ids the tests name.
    for index in 1..=9 {
        seed_node(index, None).await?;
    }
    seed_node(10, Some(9)).await?;
    seed_node(11, Some(10)).await?;
    seed_node(12, Some(11)).await?;
    for index in 13..=15 {
        seed_node(index, Some(9)).await?;
    }
    // MySQL moves its auto-increment past an explicit id; PostgreSQL's sequence needs a nudge so
    // the nodes a test creates don't reuse the seeded ids.
    let connection = db::default_connection()?;
    if connection.driver() == db::Driver::Postgres {
        connection
            .query("select setval(pg_get_serial_sequence('entities', 'id'), 15)")
            .select()
            .await?;
    }
    Ok(())
}

async fn seed_node(id: i64, parent: Option<i64>) -> laravel::Result<Entity> {
    let title = format!("Entity {id}");
    Entity::create_node(Entity::create().id(id).title(title), parent, None).await
}

/// Append a node titled `title` under `parent`.
pub async fn create(title: &str, parent: Option<i64>) -> laravel::Result<Entity> {
    Entity::create_node(Entity::create().title(title), parent, None).await
}

pub async fn find(id: i64) -> Entity {
    Entity::find_or_fail(id).await.unwrap()
}

pub fn ids(entities: &[Entity]) -> Vec<i64> {
    entities.iter().map(|entity| entity.id).collect()
}

pub fn sorted(mut ids: Vec<i64>) -> Vec<i64> {
    ids.sort_unstable();
    ids
}

/// `(id, parent_id, position)` of every node.
pub async fn slots() -> Vec<(i64, Option<i64>, i64)> {
    Entity::query()
        .order_by("id")
        .get()
        .await
        .unwrap()
        .into_iter()
        .map(|entity| (entity.id, entity.parent_id, entity.position))
        .collect()
}

/// Every closure row as `(ancestor, descendant, depth)`.
pub async fn closure_rows() -> BTreeSet<(i64, i64, i64)> {
    db::table("entities_closure")
        .select(["ancestor", "descendant", "depth"])
        .get::<(i64, i64, i64)>()
        .await
        .unwrap()
        .into_iter()
        .collect()
}

pub async fn closure_rows_of(descendant: i64) -> u64 {
    db::table("entities_closure")
        .filter(col("descendant").eq(descendant))
        .count()
        .await
        .unwrap()
}

/// Check both invariants the crate maintains: the closure table holds exactly the paths the
/// `parent_id` column implies, and each parent's children sit at positions `0..n`.
pub async fn assert_consistent() {
    assert_paths_consistent().await;
    let mut positions: BTreeMap<Option<i64>, Vec<i64>> = BTreeMap::new();
    for (_, parent, position) in slots().await {
        positions.entry(parent).or_default().push(position);
    }
    for (parent, mut positions) in positions {
        positions.sort_unstable();
        let expected: Vec<i64> = (0..i64::try_from(positions.len()).unwrap()).collect();
        assert_eq!(
            positions, expected,
            "positions under {parent:?} aren't contiguous"
        );
    }
}

/// Check that the closure table holds exactly the paths the `parent_id` column implies, for a
/// write that goes around the crate and so leaves positions as they fall.
pub async fn assert_paths_consistent() {
    let nodes = slots().await;
    let parents: BTreeMap<i64, Option<i64>> =
        nodes.iter().map(|(id, parent, _)| (*id, *parent)).collect();
    let mut expected = BTreeSet::new();
    for id in parents.keys() {
        let (mut current, mut depth) = (Some(*id), 0);
        while let Some(ancestor) = current {
            expected.insert((ancestor, *id, depth));
            current = parents[&ancestor];
            depth += 1;
        }
    }
    assert_eq!(closure_rows().await, expected, "closure table out of sync");
}
