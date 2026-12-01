//! Closure table hierarchies for [Laravel for Rust](https://crates.io/crates/laravel-rust) models:
//! a port of [`franzose/closure-table`](https://github.com/franzose/ClosureTable).
//!
//! A tree model keeps `parent_id` and `position` on its own table and every ancestor/descendant
//! pair, with its depth, in a closure table. Implement [`ClosureTable`] for the model to query
//! ancestors, descendants, children and siblings with the model's query builder, and to create,
//! move and delete nodes in transactions that keep both tables in sync. [`create_tree_tables`]
//! writes the migration, and [`to_tree`] nests a flat list of nodes.
//!
//! See the README for a full example and a comparison with the PHP package.

mod access;
mod error;
mod node;
mod schema;
mod tree;

pub use error::Error;
pub use node::ClosureTable;
pub use schema::{MIGRATION_STUB, create_closure_table, create_tree_tables, node_columns};
pub use tree::{NewNode, Node, to_tree};
