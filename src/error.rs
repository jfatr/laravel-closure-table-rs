//! The package's errors. They travel inside [`laravel::Error`]; recover them with
//! `error.downcast_ref::<laravel_closure_table::Error>()`.

/// Why a tree change was refused. Database failures keep the framework's own error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, laravel::errors::Status)]
pub enum Error {
    /// A node was asked to become its own parent. Responds with `422`.
    #[error("A node can't be moved under itself.")]
    #[status(422)]
    MoveUnderSelf,
    /// A node was asked to move under one of its own descendants, which would cut the subtree
    /// off the tree. Responds with `422`.
    #[error("A node can't be moved under one of its descendants.")]
    #[status(422)]
    MoveUnderDescendant,
    /// The parent a node was placed under doesn't exist. Responds with `404`.
    #[error("The parent node `{0}` doesn't exist.")]
    #[status(404)]
    ParentNotFound(String),
    /// The create passed to [`create_node`](crate::ClosureTable::create_node) also created rows
    /// under the new node (through a relation on the parent column), which the closure table
    /// wouldn't hold. Create nested nodes with [`create_tree`](crate::ClosureTable::create_tree).
    /// Responds with `422`.
    #[error("A node's create can't create its children; use `create_tree`.")]
    #[status(422)]
    NestedChildren,
    /// A `from..=to` range of positions ends before it starts. Responds with `422`.
    #[error("The position range {from}..={to} is empty.")]
    #[status(422)]
    EmptyRange {
        /// The first position.
        from: i64,
        /// The last position.
        to: i64,
    },
}
