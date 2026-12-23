# laravel-closure-table

Closure table hierarchies for [Laravel for Rust](https://crates.io/crates/laravel-rust) models: a
port of [`franzose/closure-table`](https://github.com/franzose/ClosureTable) (v6).

A tree model keeps `parent_id` and `position` on its own table (an adjacency list) and every
ancestor/descendant pair, with its depth, in a closure table. Reads become one indexed query at
any depth, and every write keeps both tables in sync inside one transaction.

- Ancestors, descendants, children and siblings as the model's own query builder, so you can add
  conditions, eager loads or pagination before running them.
- Create, move (with the whole subtree), reorder and delete nodes; positions stay contiguous.
- Nest flat lists into trees that serialize with a `children` array.
- A migration helper and a migration stub.

## Why a crate

laravel-rust, Rust and crates.io were checked first; this crate ports only what none of them
covers.

| Need | Native coverage |
| --- | --- |
| Parent of a node | Yes: a self-referencing `#[belongs_to(foreign_key = "parent_id")] parent: BelongsTo<Option<Category>>` (`category.parent().first()`, eager `with`). This crate doesn't duplicate it. |
| Children of a node | Partly: `#[has_many(foreign_key = "parent_id")]` lists them, but knows nothing of positions (`child_at`, siblings, ranges). |
| Ancestors / descendants at any depth | No builder support: only a hand-written `WITH RECURSIVE` through `db::query!`, which re-walks the tree on every read and returns rows, not models. |
| Keeping a closure table in sync on create, move and delete | No. |
| Contiguous sibling positions, subtree moves, cycle checks | No. |
| Existing Rust crate | None on crates.io implements closure tables (searched `closure table`, `closure-table`, `nested set`). |

## Installation

```toml
[dependencies]
laravel = { package = "laravel-rust", version = "0.5", features = ["database-sqlite"] }
laravel-closure-table = "0.5"
```

Applications on laravel-rust 0.4 stay on `laravel-closure-table = "0.4"`.

The crate uses whichever database driver your application enables on `laravel`. To build it on
its own, enable one of its `database-sqlite`, `database-postgres` or `database-mysql` features.

## Migration

`create_tree_tables` creates the node table (with `id`, `parent_id` and `position`) and its
closure table; `MIGRATION_STUB` holds the same file ready to copy, as the PHP package's
`closuretable:make` writes it.

```rust
// database/migrations/2026_12_01_000000_create_categories_table.rs
pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
    laravel_closure_table::create_tree_tables(tx, "categories", "category_closure", |table| {
        table.string("name");
    })
    .await
}
```

For an existing table, add the node columns with `node_columns(table, "categories")` and create
the closure table with `create_closure_table(tx, "category_closure", "categories")`. The rows
already there start as roots at position 0 with no paths: in the same migration, give each row
its parent and a position (`0..n` under each parent), and insert its paths into the closure
table: `(id, id, 0)` for itself, and `(ancestor, id, depth)` for each ancestor.

The closure table has `ancestor`, `descendant` and `depth`, unique on the pair, and both columns
cascade the node's deletes. `parent_id` cascades too, so deleting a row directly removes its
subtree, but it leaves a gap among its siblings' positions, and MySQL stops a cascade after 15
levels. Delete nodes with `delete_subtree`, which does neither.

The helpers create big-integer keys (`id()` and `foreign_id`). For a `Uuid`, `Ulid` or `String`
key, write the same columns with the schema builder's `foreign_uuid`, `foreign_ulid` or string
columns.

## Model

```rust
use laravel::model::{BelongsTo, Column, model};
use laravel_closure_table::ClosureTable;

#[model]
pub struct Category {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
    #[default]
    pub position: i64,
    // The framework's own relation gives the parent; the crate doesn't repeat it.
    #[belongs_to(foreign_key = "parent_id")]
    pub parent: BelongsTo<Option<Category>>,
}

impl ClosureTable for Category {
    const CLOSURE_TABLE: &'static str = "category_closure";
    const PARENT_ID: Column<Self, Option<i64>> = Category::parent_id;
    const POSITION: Column<Self, i64> = Category::position;
}
```

`ANCESTOR`, `DESCENDANT` and `DEPTH` name the closure table's columns if yours differ. The key
may be any model key type (`i64`, `Uuid`, `Ulid`, `String`); the closure columns hold the same,
and the migration helpers only create the integer one (see [Migration](#migration)).

## Usage

```rust
use laravel_closure_table::{ClosureTable, NewNode};

async fn example() -> laravel::Result<()> {
    // Create: under a parent (or `None` for a root), at a position (or `None` to append).
    let books = Category::create_node(Category::create().name("Books"), None, None).await?;
    let fiction = Category::create_node(Category::create().name("Fiction"), Some(books.id), None).await?;
    let poetry = Category::create_node(Category::create().name("Poetry"), Some(books.id), Some(0)).await?;

    // Or a whole tree at once.
    Category::create_tree(
        vec![NewNode::new(Category::create().name("Music"))
            .children([NewNode::new(Category::create().name("Jazz"))])],
        None,
    )
    .await?;

    // Queries are `Builder<Category>`: add clauses, then run them.
    let parents = fiction.ancestors().get().await?;
    let subtree = books.descendants().filter(Category::name.contains("o")).count().await?;
    let first = books.first_child().first().await?; // Poetry
    let next = poetry.next_sibling().first().await?; // Fiction
    let depth = fiction.depth().await?; // 1

    // Move a node with its subtree, reorder, or make it a root.
    let mut fiction = fiction;
    fiction.move_to(Some(0), Some(poetry.id)).await?; // under Poetry, first
    fiction.make_root(None).await?; // last root

    // Nested trees serialize as the model plus `children`.
    let tree = Category::tree().await?;
    let json = serde_json::to_string(&tree)?;

    // Delete the descendants, or the node with them.
    books.delete_subtree(true).await?;
    Ok(())
}
```

Writes run in a transaction on the model's connection with bound values, and refuse moves that
would break the tree with `laravel_closure_table::Error` (`422`) or a missing parent (`404`):

```rust
let error = node.move_to(Some(0), Some(child_id)).await.unwrap_err();
assert_eq!(
    error.downcast_ref::<laravel_closure_table::Error>(),
    Some(&laravel_closure_table::Error::MoveUnderDescendant),
);
```

`create_node` replaces the parent and position the create gives, and refuses a create that also
creates rows under the new node (`NestedChildren`): nest nodes with `create_tree`. A create made
through a `#[has_many]` relation on the parent column (`books.subcategories().create()`) still
inserts under that relation's parent, which must exist, before the node moves where you asked.

Writes lock the rows they decide from before reading them: the node, and the parent with its
ancestors (every root at the top level). Concurrent writes under the same parent, or moves that
could form a cycle together, run one after the other. Two writes that lock in a different order
may end with the database's deadlock error and a rollback; retry them, for example with
`transaction_with_attempts`. On PostgreSQL, two roots created at once on a table with no rows at
all have nothing to lock and may share a position. SQLite has no row locks: laravel-rust begins
its transactions there with `BEGIN IMMEDIATE`, so a write takes the database's write lock before it
reads and concurrent writes wait for one another, up to the connection's busy timeout.

laravel-rust runs a query again when its connection drops, but never inside a transaction, so no
part of a tree write runs twice. A write that loses its connection fails with an error that
`laravel::db::is_lost_connection` recognizes, and the database rolls it back. The exception is a
connection lost during the commit: the write returns the same error, but may have been stored.
Read the tree before you repeat it, because a second `create_node` adds another node, and a second
`remove_child` removes the child that took the first one's position.

On PostgreSQL, run every transaction that writes the tree at `READ COMMITTED` (the default), or
every one at `SERIALIZABLE`. `REPEATABLE READ` and `SERIALIZABLE` keep the snapshot the
transaction started with, even for locking reads, so a sibling another write committed since
stays invisible and two writes may leave positions repeated or with a gap. `SERIALIZABLE` detects
that conflict and rolls back only when every writer involved is `SERIALIZABLE`: one writer at
`SERIALIZABLE` or `REPEATABLE READ` racing another at `READ COMMITTED` gets no such protection.
This holds whether the level is set for the session or for an outer transaction. MySQL's
`REPEATABLE READ`, its default, is fine: locking reads and updates there read the latest
committed rows.

Queries read the node's parent and position from the struct. `move_to`, `add_sibling` and
`refresh_node` refresh it; refresh other copies of a node that a write moved.

## Comparison with `franzose/closure-table`

| PHP (`Entity`) | Rust (`ClosureTable`) | Notes |
| --- | --- | --- |
| `class Category extends Entity`, `$closure` model | `impl ClosureTable for Category` with `CLOSURE_TABLE`, `PARENT_ID`, `POSITION` | No closure model: the closure table is written with the query builder. Column names are constants. |
| `closuretable:make` command | `create_tree_tables`, `node_columns`, `create_closure_table`, `MIGRATION_STUB` | Generates no model file. |
| `isRoot()`, `isParent()` | `is_root()`, `has_children().await` | |
| `getParent()`, `parent()` | Not in the crate: the model's own `#[belongs_to]` relation, `parent().first().await` | Native laravel-rust. |
| `ancestors()`, `ancestorsWithSelf()`, `ancestorsOf($id)`, `ancestorsWithSelfOf($id)` | `ancestors()`, `ancestors_with_self()`, `ancestors_of(&id)`, `ancestors_with_self_of(&id)` | Builders; `getAncestors`, `countAncestors`, `hasAncestors`, `getAncestorsWhere` are `.get()`, `.count()`, `.exists()`, `.filter(..)` on them. |
| `descendants*()` and `getDescendants*` | `descendants()`, `descendants_with_self()`, `descendants_of(&id)`, `descendants_with_self_of(&id)` | Same. Filtered with a key subquery instead of a join, so no closure columns leak into the model's columns. |
| `getAncestorsTree()`, `getDescendantsTree()` | `ancestors_tree()`, `descendants_tree()` | |
| `children()`, `getChildren()`, `countChildren()`, `hasChildren()` | `children()`, `children_of(&id)` | Ordered by position. |
| `childAt`, `firstChild`, `lastChild`, `childrenRange` | `child_at`, `first_child`, `last_child`, `children_range(from, Option<to>)` | Run with `.first()` / `.get()`. |
| `siblings`, `neighbors`, `siblingAt`, `firstSibling`, `lastSibling`, `prevSibling(s)`, `nextSibling(s)`, `siblingsRange` | same names in snake case | Siblings exclude the node by key rather than by position. `*Of($id)` variants: load the node first. |
| — | `depth()`, `is_ancestor_of(&id)`, `is_descendant_of(&id)`, `roots()` | Answered from the closure table. `getRoots()` is `roots().get()`. |
| `addChild`, `addChildren`, `addSibling`, `addSiblings` | `add_child`, `add_children`, `add_sibling` | `add_children` is one transaction and updates the structs only once it commits. For several siblings, `add_children` on their parent. |
| `moveTo($position, $parent)`, `makeRoot($position)` | `move_to(Option<position>, Option<parent>)`, `make_root(Option<position>)` | `None` appends. Uses the stored slot, not the possibly stale struct. Errors are typed instead of `InvalidArgumentException`. |
| `save()` with `parent_id` / `position` changed | `create_node(create, parent, position)` / `move_to` | The model's own `create`/`update` don't touch the closure table: use these. |
| `createFromArray($tree)` | `create_tree(Vec<NewNode<_>>, parent)` | |
| `create()` with nested children | `create_node` refuses it with `NestedChildren` | A nested create would write rows the closure table doesn't hold: use `create_tree`. |
| `removeChild($position, $force)`, `removeChildren($from, $to, $force)` | `remove_child(position)`, `remove_children(from, Option<to>)` | Delete the child's subtree too (PHP leaves grandchildren orphaned as roots via `ON DELETE SET NULL`). |
| `deleteSubtree($withSelf, $force)` | `delete_subtree(with_self)` | Hard deletes: laravel-rust models have no soft deletes. Closes the gap among siblings, at any depth and size. |
| `Collection::toTree()`, `getChildAt`, `getFirstChild`, `getLastChild`, `hasChildren` | `to_tree(models)`, `Node::child_at`, `first_child`, `last_child`, `has_children`, `flatten` | `Node { model, children }` serializes flat, with `children`. |
| `getTree()`, `getTreeWhere()`, `getTreeByQuery()` | `tree()`, `tree_of(query)` | |
| `real_depth` column (deprecated) | — | `depth()` reads the closure table. |
| Eloquent model events on moves | — | Writes go through the query builder, so `Updated`/`Deleted` aren't dispatched for moved or deleted rows. |

Positions follow the PHP rules: a requested position is clamped to `0..=last + 1` (to the last
slot when reordering under the same parent), inserting shifts the following siblings up, and
moving away or deleting shifts them down.

## Development

```sh
scripts/check
```

runs formatting, clippy (pedantic, `-D warnings`), the integration tests on in-memory SQLite,
doctests and docs. The same integration tests run on PostgreSQL or MySQL when a server URL is set,
with the driver's feature and one thread (every test refreshes the one server database):

```sh
POSTGRES_URL=postgres://postgres:postgres@localhost/closure_table \
    cargo test --features database-postgres -- --test-threads=1
MYSQL_URL=mysql://root:root@localhost/closure_table \
    cargo test --features database-mysql -- --test-threads=1
```

`tests/lost_connections.rs` loses the connection at every message of each write, which needs one of
those servers: on SQLite those tests print `SKIPPED`. They drop and create the `entities` and
`entities_closure` tables of the database the URL names, so give them one of their own.

See [AGENTS.md](AGENTS.md) for the conventions.
