//! The [`ClosureTable`] trait: tree queries and tree writes for a model.

use crate::Error;
use crate::access;
use crate::tree::{NewNode, Node, to_tree};
use laravel::db::{self, Builder, Condition, Connection, Expr, Nullable, Value, Values, col};
use laravel::model::{Column, Model};
use std::collections::{BTreeMap, HashSet};
use std::future::{Future, IntoFuture};
use std::pin::Pin;

/// A model stored as a tree: an adjacency list (`parent_id` and `position` on the model's
/// table) kept in sync with a closure table that holds every ancestor and descendant pair.
///
/// Implement it with three constants. The model needs a nullable parent column of the key's
/// type and an `i64` position column, which the database defaults to 0
/// ([`node_columns`](crate::node_columns) creates both):
///
/// ```
/// use laravel::model::{Column, model};
/// use laravel_closure_table::ClosureTable;
///
/// #[model]
/// pub struct Category {
///     pub id: i64,
///     pub name: String,
///     pub parent_id: Option<i64>,
///     #[default]
///     pub position: i64,
/// }
///
/// impl ClosureTable for Category {
///     const CLOSURE_TABLE: &'static str = "category_closure";
///     const PARENT_ID: Column<Self, Option<i64>> = Category::parent_id;
///     const POSITION: Column<Self, i64> = Category::position;
/// }
/// ```
///
/// Queries ([`ancestors`](Self::ancestors), [`children`](Self::children),
/// [`siblings`](Self::siblings), ...) return the model's query builder, so you may add
/// conditions, eager loads or pagination and run it with `get`, `first`, `count` or `exists`.
/// They read the node's parent and position from the struct, so refresh a node that another
/// write moved.
///
/// Writes ([`create_node`](Self::create_node), [`move_to`](Self::move_to),
/// [`delete_subtree`](Self::delete_subtree), ...) run in one transaction on the model's
/// connection, with bound values, and keep positions contiguous: inserting a node shifts the
/// siblings after it, and moving or deleting one closes the gap it leaves. They write rows
/// directly, so they don't dispatch the model's `Updated` or `Deleted` events.
pub trait ClosureTable: Model {
    /// The closure table, such as `category_closure`.
    const CLOSURE_TABLE: &'static str;
    /// The column holding the parent's key, `None` for a root.
    const PARENT_ID: Column<Self, Option<Self::Key>>;
    /// The column holding the node's position among its siblings, from 0.
    const POSITION: Column<Self, i64>;
    /// The closure table's ancestor column.
    const ANCESTOR: &'static str = "ancestor";
    /// The closure table's descendant column.
    const DESCENDANT: &'static str = "descendant";
    /// The closure table's depth column: 0 for a node with itself, 1 for its parent, and so on.
    const DEPTH: &'static str = "depth";

    /// The node's key.
    fn key(&self) -> &Self::Key {
        access::get(Self::META.key, self)
    }

    /// The parent's key, or `None` for a root.
    fn parent_key(&self) -> Option<&Self::Key> {
        access::get(Self::PARENT_ID, self).as_ref()
    }

    /// The node's position among its siblings.
    fn position(&self) -> i64 {
        *access::get(Self::POSITION, self)
    }

    /// Whether the node has no parent.
    fn is_root(&self) -> bool {
        self.parent_key().is_none()
    }

    // ---------------------------------------------------------------------------------------
    // Queries by key
    // ---------------------------------------------------------------------------------------

    /// The root nodes, ordered by position.
    fn roots() -> Builder<Self> {
        access::query::<Self>()
            .filter(Self::PARENT_ID.is_null())
            .order_by(Self::POSITION.asc())
    }

    /// The ancestors of the node `key`, nearest or farthest in no particular order.
    fn ancestors_of(key: &Self::Key) -> Builder<Self> {
        closure_scope::<Self>(Self::ANCESTOR, Self::DESCENDANT, key, false)
    }

    /// The node `key` and its ancestors.
    fn ancestors_with_self_of(key: &Self::Key) -> Builder<Self> {
        closure_scope::<Self>(Self::ANCESTOR, Self::DESCENDANT, key, true)
    }

    /// The descendants of the node `key`, at any depth.
    fn descendants_of(key: &Self::Key) -> Builder<Self> {
        closure_scope::<Self>(Self::DESCENDANT, Self::ANCESTOR, key, false)
    }

    /// The node `key` and its descendants.
    fn descendants_with_self_of(key: &Self::Key) -> Builder<Self> {
        closure_scope::<Self>(Self::DESCENDANT, Self::ANCESTOR, key, true)
    }

    /// The children of the node `key`, ordered by position.
    fn children_of(key: &Self::Key) -> Builder<Self> {
        siblings_under::<Self>(Some(key))
    }

    // ---------------------------------------------------------------------------------------
    // Queries from a node
    // ---------------------------------------------------------------------------------------

    /// The node's ancestors.
    fn ancestors(&self) -> Builder<Self> {
        Self::ancestors_of(self.key())
    }

    /// The node and its ancestors.
    fn ancestors_with_self(&self) -> Builder<Self> {
        Self::ancestors_with_self_of(self.key())
    }

    /// The node's descendants.
    fn descendants(&self) -> Builder<Self> {
        Self::descendants_of(self.key())
    }

    /// The node and its descendants.
    fn descendants_with_self(&self) -> Builder<Self> {
        Self::descendants_with_self_of(self.key())
    }

    /// The node's children, ordered by position.
    fn children(&self) -> Builder<Self> {
        Self::children_of(self.key())
    }

    /// The child at `position`.
    fn child_at(&self, position: i64) -> Builder<Self> {
        self.children().filter(Self::POSITION.eq(position))
    }

    /// The first child.
    fn first_child(&self) -> Builder<Self> {
        self.child_at(0)
    }

    /// The last child: run it with `first`.
    fn last_child(&self) -> Builder<Self> {
        access::query::<Self>()
            .filter(Self::PARENT_ID.eq(self.key().clone()))
            .order_by(Self::POSITION.desc())
    }

    /// The children from position `from` to `to`, both included, or to the last one when `to`
    /// is `None`.
    fn children_range(&self, from: i64, to: Option<i64>) -> Builder<Self> {
        self.children().filter(range::<Self>(from, to))
    }

    /// The nodes with the same parent, without the node itself, ordered by position.
    fn siblings(&self) -> Builder<Self> {
        siblings_under::<Self>(self.parent_key()).filter(Self::META.key.ne(self.key().clone()))
    }

    /// The siblings right before and right after the node.
    fn neighbors(&self) -> Builder<Self> {
        let position = self.position();
        self.siblings()
            .filter(Self::POSITION.is_in([position - 1, position + 1]))
    }

    /// The sibling at `position`.
    fn sibling_at(&self, position: i64) -> Builder<Self> {
        self.siblings().filter(Self::POSITION.eq(position))
    }

    /// The first sibling.
    fn first_sibling(&self) -> Builder<Self> {
        self.sibling_at(0)
    }

    /// The last sibling: run it with `first`.
    fn last_sibling(&self) -> Builder<Self> {
        access::query::<Self>()
            .filter(parent_is::<Self>(self.parent_key()))
            .filter(Self::META.key.ne(self.key().clone()))
            .order_by(Self::POSITION.desc())
    }

    /// The sibling right before the node.
    fn prev_sibling(&self) -> Builder<Self> {
        self.sibling_at(self.position() - 1)
    }

    /// The siblings before the node.
    fn prev_siblings(&self) -> Builder<Self> {
        self.siblings().filter(Self::POSITION.lt(self.position()))
    }

    /// The sibling right after the node.
    fn next_sibling(&self) -> Builder<Self> {
        self.sibling_at(self.position() + 1)
    }

    /// The siblings after the node.
    fn next_siblings(&self) -> Builder<Self> {
        self.siblings().filter(Self::POSITION.gt(self.position()))
    }

    /// The siblings from position `from` to `to`, both included, or to the last one when `to`
    /// is `None`.
    fn siblings_range(&self, from: i64, to: Option<i64>) -> Builder<Self> {
        self.siblings().filter(range::<Self>(from, to))
    }

    // ---------------------------------------------------------------------------------------
    // Reads
    // ---------------------------------------------------------------------------------------

    /// How many ancestors the node has: 0 for a root.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    fn depth(&self) -> impl Future<Output = laravel::Result<u64>> + Send {
        let paths = paths::<Self>(Self::DESCENDANT, self.key())
            .map(|paths| paths.filter(col(Self::DEPTH).gt(0)));
        async move { paths?.count().await }
    }

    /// Whether the node has children.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    fn has_children(&self) -> impl Future<Output = laravel::Result<bool>> + Send {
        let children = self.children();
        async move { children.exists().await }
    }

    /// Whether the node is an ancestor of the node `key`.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    fn is_ancestor_of(
        &self,
        key: &Self::Key,
    ) -> impl Future<Output = laravel::Result<bool>> + Send {
        is_path::<Self>(self.key(), key)
    }

    /// Whether the node is a descendant of the node `key`.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    fn is_descendant_of(
        &self,
        key: &Self::Key,
    ) -> impl Future<Output = laravel::Result<bool>> + Send {
        is_path::<Self>(key, self.key())
    }

    /// Every node, nested under its parent.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    fn tree() -> impl Future<Output = laravel::Result<Vec<Node<Self>>>> + Send {
        Self::tree_of(access::query::<Self>())
    }

    /// The nodes `query` returns, nested under their parents. A node whose parent the query
    /// leaves out becomes a top-level node.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    fn tree_of(
        query: Builder<Self>,
    ) -> impl Future<Output = laravel::Result<Vec<Node<Self>>>> + Send {
        async move { Ok(to_tree(query.get().await?)) }
    }

    /// The node's descendants, nested: the top level holds its children.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    fn descendants_tree(&self) -> impl Future<Output = laravel::Result<Vec<Node<Self>>>> + Send {
        Self::tree_of(self.descendants())
    }

    /// The node's ancestors, nested: the top level holds the root, down to the node's parent.
    ///
    /// # Errors
    ///
    /// Fails when the query fails.
    fn ancestors_tree(&self) -> impl Future<Output = laravel::Result<Vec<Node<Self>>>> + Send {
        Self::tree_of(self.ancestors())
    }

    // ---------------------------------------------------------------------------------------
    // Writes
    // ---------------------------------------------------------------------------------------

    /// Run `create` and put the new row under `parent` (`None` for a root) at `position`, or
    /// after the last sibling when `position` is `None`. Returns the stored node.
    ///
    /// `create` is any create of the model, such as `Category::create().name("Books")` or
    /// `create!(Category { name: "Books" })`; the parent and position it gives are replaced before
    /// the insert. A create made through a `#[has_many]` relation on the parent column, such as
    /// `books.subcategories().create()`, still inserts under that relation's parent, which must
    /// exist, before the node moves to `parent`: the framework's relation overrides any value
    /// set. A position past the last sibling appends, and a negative one prepends.
    ///
    /// # Errors
    ///
    /// Fails with [`Error::ParentNotFound`] when `parent` doesn't exist, with
    /// [`Error::NestedChildren`] when the create also creates rows under the new node (create those
    /// with [`create_tree`](Self::create_tree)), or when the create or a query fails. Nothing is
    /// written then.
    fn create_node(
        create: Self::Create,
        parent: Option<Self::Key>,
        position: Option<i64>,
    ) -> impl Future<Output = laravel::Result<Self>> + Send
    where
        Self::Key: Nullable,
        for<'v> Value<'v>: From<Self::Key>,
        <Self::Create as IntoFuture>::IntoFuture: Send,
    {
        async move {
            let connection = connection::<Self>()?;
            connection
                .transaction(async |_| {
                    lock_level::<Self>(&connection, parent.as_ref()).await?;
                    let create = access::set(create, Self::PARENT_ID, parent.clone());
                    // `place` gives the final position: none the caller set reaches the insert.
                    let create = access::set(create, Self::POSITION, 0);
                    let node = create.await?;
                    let key = node.key().clone();
                    if Self::children_of(&key).exists().await? {
                        return Err(Error::NestedChildren.into());
                    }
                    place::<Self>(&connection, &key, None, parent.as_ref(), position).await?;
                    insert_paths::<Self>(&connection, &key, parent.as_ref()).await?;
                    lock_node::<Self>(&key).await
                })
                .await
        }
    }

    /// Create `nodes` and their children under `parent`, appended after its last child, as the
    /// PHP package's `createFromArray`. Returns the created nodes, nested.
    ///
    /// # Errors
    ///
    /// Fails as [`create_node`](Self::create_node) does. Nothing is written then.
    fn create_tree(
        nodes: Vec<NewNode<Self::Create>>,
        parent: Option<Self::Key>,
    ) -> impl Future<Output = laravel::Result<Vec<Node<Self>>>> + Send
    where
        Self::Key: Nullable,
        for<'v> Value<'v>: From<Self::Key>,
        <Self::Create as IntoFuture>::IntoFuture: Send,
    {
        async move {
            let connection = connection::<Self>()?;
            connection
                .transaction(async |_| {
                    lock_level::<Self>(&connection, parent.as_ref()).await?;
                    create_level::<Self>(nodes, parent).await
                })
                .await
        }
    }

    /// Move the node under `parent` (`None` to make it a root) at `position`, or after the last
    /// sibling when `position` is `None`, as the PHP package's `moveTo`. The node's subtree
    /// moves with it, and the struct is refreshed from the database.
    ///
    /// Moving inside the same parent reorders the siblings between the old and the new position.
    /// Moving to another parent closes the gap under the old one and shifts the new siblings.
    ///
    /// # Errors
    ///
    /// Fails with [`Error::MoveUnderSelf`] or [`Error::MoveUnderDescendant`] when the move would
    /// break the tree, [`Error::ParentNotFound`] when `parent` doesn't exist, or when a query
    /// fails. Nothing is written then.
    fn move_to(
        &mut self,
        position: Option<i64>,
        parent: Option<Self::Key>,
    ) -> impl Future<Output = laravel::Result<()>> + Send {
        let key = self.key().clone();
        async move {
            *self = move_node::<Self>(key, position, parent).await?;
            Ok(())
        }
    }

    /// Make the node a root at `position`, or after the last root when `None`.
    ///
    /// # Errors
    ///
    /// Fails as [`move_to`](Self::move_to) does.
    fn make_root(
        &mut self,
        position: Option<i64>,
    ) -> impl Future<Output = laravel::Result<()>> + Send {
        self.move_to(position, None)
    }

    /// Move `child` under this node at `position`, or after the last child when `None`.
    ///
    /// # Errors
    ///
    /// Fails as [`move_to`](Self::move_to) does.
    fn add_child<'a>(
        &self,
        child: &'a mut Self,
        position: Option<i64>,
    ) -> impl Future<Output = laravel::Result<()>> + Send + 'a {
        child.move_to(position, Some(self.key().clone()))
    }

    /// Move `children` under this node, one after another: the first to position `from` (or after
    /// the last child when `None`), the next to `from + 1`, and so on, as the PHP package's
    /// `addChildren`. A child already under this node is reordered from its current slot, so
    /// later moves can shift it. One transaction moves them all, and the structs are refreshed
    /// once it commits.
    ///
    /// # Errors
    ///
    /// Fails as [`move_to`](Self::move_to) does. Nothing is written then, and `children` keep the
    /// values they had.
    fn add_children<'a>(
        &self,
        children: &'a mut [Self],
        from: Option<i64>,
    ) -> impl Future<Output = laravel::Result<()>> + Send + 'a {
        let key = self.key().clone();
        async move {
            let connection = connection::<Self>()?;
            let moved = connection
                .transaction(async |_| {
                    // Every lock the moves need, before any of them reads.
                    lock_level::<Self>(&connection, Some(&key)).await?;
                    for child in children.iter() {
                        lock_node::<Self>(child.key()).await?;
                    }
                    let mut position = from;
                    for child in children.iter() {
                        // Boxed: a move nests its own transaction future, which would make this one large.
                        Box::pin(move_node::<Self>(
                            child.key().clone(),
                            position,
                            Some(key.clone()),
                        ))
                        .await?;
                        position = position.map(|position| position.saturating_add(1));
                    }
                    // A later move can shift an earlier child: read every final slot.
                    let mut moved = Vec::with_capacity(children.len());
                    for child in children.iter() {
                        moved.push(lock_node::<Self>(child.key()).await?);
                    }
                    Ok(moved)
                })
                .await?;
            children.clone_from_slice(&moved);
            Ok(())
        }
    }

    /// Move `sibling` next to this node, under the same parent, at `position`, or after the
    /// last sibling when `None`. This node is refreshed, since its own position may shift.
    ///
    /// # Errors
    ///
    /// Fails as [`move_to`](Self::move_to) does.
    fn add_sibling(
        &mut self,
        sibling: &mut Self,
        position: Option<i64>,
    ) -> impl Future<Output = laravel::Result<()>> + Send {
        let parent = self.parent_key().cloned();
        let key = self.key().clone();
        let sibling_key = sibling.key().clone();
        async move {
            let (moved, refreshed) = connection::<Self>()?
                .transaction(async |_| {
                    // Boxed: a move nests its own transaction future, which would make this one large.
                    let moved = Box::pin(move_node::<Self>(sibling_key, position, parent)).await?;
                    Ok((moved, lock_node::<Self>(&key).await?))
                })
                .await?;
            // Only once the transaction commits: a rollback leaves both structs as they were.
            *sibling = moved;
            *self = refreshed;
            Ok(())
        }
    }

    /// Reload the node's columns from the database. It reads from the connection's writer, as
    /// laravel-rust's `refresh` does, so a read replica that lags behind can't hand back the slot
    /// a write just changed.
    ///
    /// # Errors
    ///
    /// Fails when the node no longer exists or the query fails.
    fn refresh_node(&mut self) -> impl Future<Output = laravel::Result<()>> + Send {
        let key = self.key().clone();
        async move {
            *self = access::query::<Self>()
                .use_write_connection()
                .find_or_fail(key)
                .await?;
            Ok(())
        }
    }

    /// Delete the node's descendants, and the node too when `with_self`, with their closure
    /// rows. Deleting the node closes the gap it leaves among its siblings. Returns how many
    /// nodes were deleted.
    ///
    /// The PHP package soft deletes by default; laravel-rust models have no soft deletes, so the
    /// rows are removed.
    ///
    /// # Errors
    ///
    /// Fails when a query fails. Nothing is written then.
    fn delete_subtree(&self, with_self: bool) -> impl Future<Output = laravel::Result<u64>> + Send {
        let key = self.key().clone();
        async move {
            let connection = connection::<Self>()?;
            connection
                .transaction(async |_| delete_subtree::<Self>(&connection, &key, with_self).await)
                .await
        }
    }

    /// Delete the child at `position` with its subtree, and close the gap it leaves. Returns how
    /// many nodes were deleted: 0 when there is no child there.
    ///
    /// # Errors
    ///
    /// Fails when a query fails. Nothing is written then.
    fn remove_child(&self, position: i64) -> impl Future<Output = laravel::Result<u64>> + Send {
        self.remove_children(position, Some(position))
    }

    /// Delete the children from `from` to `to` (both included, or to the last one when `None`)
    /// with their subtrees, and close the gap they leave. Returns how many nodes were deleted.
    ///
    /// # Errors
    ///
    /// Fails with [`Error::EmptyRange`] when `to` is before `from`, or when a query fails.
    /// Nothing is written then.
    fn remove_children(
        &self,
        from: i64,
        to: Option<i64>,
    ) -> impl Future<Output = laravel::Result<u64>> + Send {
        let key = self.key().clone();
        let doomed = self
            .children_range(from, to)
            .order_by(Self::POSITION.desc());
        async move {
            if let Some(to) = to.filter(|to| *to < from) {
                return Err(Error::EmptyRange { from, to }.into());
            }
            let connection = connection::<Self>()?;
            connection
                .transaction(async |_| {
                    let node = access::query::<Self>()
                        .filter(Self::META.key.eq(key.clone()))
                        .lock_for_update()
                        .first()
                        .await?;
                    // A node deleted since the struct was read has no children to remove.
                    if node.is_none() {
                        return Ok(0);
                    }
                    lock_level::<Self>(&connection, Some(&key)).await?;
                    let mut deleted = 0;
                    // Last first, so each deletion's shift leaves the earlier ones in place.
                    for child in doomed.lock_for_update().get().await? {
                        deleted += delete_subtree::<Self>(&connection, child.key(), true).await?;
                    }
                    Ok(deleted)
                })
                .await
        }
    }
}

// -------------------------------------------------------------------------------------------
// Helpers
// -------------------------------------------------------------------------------------------

/// The connection the model's queries run on.
fn connection<M: Model>() -> laravel::Result<Connection> {
    match M::META.connection {
        Some(name) => db::connection(name),
        None => db::default_connection(),
    }
}

/// A bound value for a key, usable where the builder takes an expression.
fn bound<M: Model>(key: &M::Key) -> Expr {
    db::expr(key.clone())
}

/// `M` rows whose key is in the closure column `select` of the paths whose `by` column is `key`.
fn closure_scope<M: ClosureTable>(
    select: &str,
    by: &str,
    key: &M::Key,
    with_self: bool,
) -> Builder<M> {
    let depth = if with_self {
        col(M::DEPTH).ge(0)
    } else {
        col(M::DEPTH).gt(0)
    };
    let keys = db::table(M::CLOSURE_TABLE)
        .select([select])
        .filter(col(by).eq(bound::<M>(key)))
        .filter(depth);
    access::query::<M>().filter(M::META.key.is_in(keys))
}

/// The closure rows whose `by` column is `key`, on the model's connection.
fn paths<M: ClosureTable>(by: &str, key: &M::Key) -> laravel::Result<Builder> {
    Ok(connection::<M>()?
        .table(M::CLOSURE_TABLE)
        .filter(col(by).eq(bound::<M>(key))))
}

/// Whether `ancestor` is a strict ancestor of `descendant`.
fn is_path<M: ClosureTable>(
    ancestor: &M::Key,
    descendant: &M::Key,
) -> impl Future<Output = laravel::Result<bool>> + Send + use<M> {
    let paths = paths::<M>(M::ANCESTOR, ancestor).map(|paths| {
        paths
            .filter(col(M::DESCENDANT).eq(bound::<M>(descendant)))
            .filter(col(M::DEPTH).gt(0))
    });
    async move { paths?.exists().await }
}

/// [`is_path`] as a locking read, for a write deciding from it: at read committed, and under
/// MySQL's repeatable read, a locking read sees the latest committed paths (see the README on
/// PostgreSQL's repeatable read).
async fn is_path_locked<M: ClosureTable>(
    connection: &Connection,
    ancestor: &M::Key,
    descendant: &M::Key,
) -> laravel::Result<bool> {
    let found: Vec<M::Key> = connection
        .table(M::CLOSURE_TABLE)
        .select([M::ANCESTOR])
        .filter(col(M::ANCESTOR).eq(bound::<M>(ancestor)))
        .filter(col(M::DESCENDANT).eq(bound::<M>(descendant)))
        .filter(col(M::DEPTH).gt(0))
        .limit(1)
        .lock_for_update()
        .pluck(M::ANCESTOR)
        .await?;
    Ok(!found.is_empty())
}

fn parent_is<M: ClosureTable>(parent: Option<&M::Key>) -> Condition {
    match parent {
        Some(parent) => M::PARENT_ID.eq(parent.clone()),
        None => M::PARENT_ID.is_null(),
    }
}

/// The nodes under `parent` (the roots for `None`), ordered by position.
fn siblings_under<M: ClosureTable>(parent: Option<&M::Key>) -> Builder<M> {
    access::query::<M>()
        .filter(parent_is::<M>(parent))
        .order_by(M::POSITION.asc())
}

fn range<M: ClosureTable>(from: i64, to: Option<i64>) -> Condition {
    let from = M::POSITION.ge(from);
    match to {
        Some(to) => from & M::POSITION.le(to),
        None => from,
    }
}

/// Move the node `key` under `parent` at `position`, as [`ClosureTable::move_to`] describes,
/// and return its stored row. It touches no struct, so a caller's batch that rolls back leaves
/// the caller's structs as they were.
async fn move_node<M: ClosureTable>(
    key: M::Key,
    position: Option<i64>,
    parent: Option<M::Key>,
) -> laravel::Result<M> {
    let connection = connection::<M>()?;
    connection
        .transaction(async |_| {
            if parent.as_ref() == Some(&key) {
                return Err(Error::MoveUnderSelf.into());
            }
            // The stored slot, not the struct's: another write may have moved it.
            let current = lock_node::<M>(&key).await?;
            let old = (current.parent_key().cloned(), current.position());
            lock_level::<M>(&connection, old.0.as_ref()).await?;
            lock_level::<M>(&connection, parent.as_ref()).await?;
            if let Some(parent) = &parent
                && is_path_locked::<M>(&connection, &key, parent).await?
            {
                return Err(Error::MoveUnderDescendant.into());
            }
            let reparenting = old.0 != parent;
            place::<M>(&connection, &key, Some(old), parent.as_ref(), position).await?;
            if reparenting {
                move_paths::<M>(&connection, &key, parent.as_ref()).await?;
            }
            lock_node::<M>(&key).await
        })
        .await
}

/// Lock the node `key` until the transaction ends, and return its stored row.
///
/// Writes take their locks first, so what they decide from (positions, paths, the stored slot)
/// can't change under them, and every read they decide from is itself a locking read, which
/// sees the latest committed rows at read committed and under MySQL's repeatable read, even
/// inside an outer transaction that already read. PostgreSQL's repeatable read and serializable
/// keep their snapshot for locking reads too; see the README.
/// Writes also read back the rows they return through it. SQLite has no row locks and
/// serializes writers instead.
async fn lock_node<M: ClosureTable>(key: &M::Key) -> laravel::Result<M> {
    access::query::<M>()
        .lock_for_update()
        .find_or_fail(key.clone())
        .await
}

/// Lock the level under `parent`: the parent and each of its ancestors, or every root for
/// `None`, until the transaction ends. Writes under the same parent then run one at a time, and a
/// move can't race another move into a cycle: a cycle needs one moved node to be an ancestor of
/// the other's new parent, whose row both lock.
///
/// The ancestors are read again until no new one appears, because a move of an ancestor that
/// commits while this waits changes the path: each read is a new locking statement, which sees it
/// at read committed and under MySQL's repeatable read (PostgreSQL's repeatable read keeps its
/// snapshot; see the README).
async fn lock_level<M: ClosureTable>(
    connection: &Connection,
    parent: Option<&M::Key>,
) -> laravel::Result<()> {
    let key = M::META.key.name();
    let Some(parent) = parent else {
        connection
            .table(M::META.table)
            .select([key])
            .filter(M::PARENT_ID.is_null())
            .lock_for_update()
            .pluck::<M::Key>(key)
            .await?;
        return Ok(());
    };
    let mut locked: HashSet<M::Key> = HashSet::new();
    loop {
        let ancestors: Vec<M::Key> = connection
            .table(M::CLOSURE_TABLE)
            .filter(col(M::DESCENDANT).eq(bound::<M>(parent)))
            .lock_for_update()
            .pluck(M::ANCESTOR)
            .await?;
        if ancestors.is_empty() {
            return Err(Error::ParentNotFound(parent.to_string()).into());
        }
        let new: Vec<Expr> = ancestors
            .into_iter()
            .filter(|ancestor| locked.insert(ancestor.clone()))
            .map(|ancestor| bound::<M>(&ancestor))
            .collect();
        if new.is_empty() {
            return Ok(());
        }
        connection
            .table(M::META.table)
            .select([key])
            .filter(col(key).is_in(new))
            .lock_for_update()
            .pluck::<M::Key>(key)
            .await?;
    }
}

/// The rows of the node table under `parent`, other than the node `key`, on `connection`.
fn others_under<M: ClosureTable>(
    connection: &Connection,
    key: &M::Key,
    parent: Option<&M::Key>,
) -> Builder {
    connection
        .table(M::META.table)
        .filter(parent_is::<M>(parent))
        .filter(col(M::META.key.name()).ne(bound::<M>(key)))
}

/// Give the node `key` the slot `position` under `parent`, shifting siblings so positions stay
/// contiguous. `old` is the node's current slot, or `None` for a new node that has none yet.
///
/// Positions are clamped to `0..=latest`, where `latest` is one past the last other sibling, as
/// the PHP package's `saving` hook does.
async fn place<M: ClosureTable>(
    connection: &Connection,
    key: &M::Key,
    old: Option<(Option<M::Key>, i64)>,
    parent: Option<&M::Key>,
    position: Option<i64>,
) -> laravel::Result<()> {
    let column = M::POSITION.name();
    // One row, read with a lock so it is the latest committed (at read committed, and under
    // MySQL's repeatable read; `lock_level` already serializes the level). PostgreSQL refuses
    // `FOR UPDATE` with an aggregate, hence no `max`.
    let last_other = others_under::<M>(connection, key, parent)
        .select([column])
        .order_by(col(column).desc())
        .limit(1)
        .lock_for_update()
        .pluck::<i64>(column)
        .await?
        .into_iter()
        .next();
    let same_parent = old
        .as_ref()
        .filter(|(old_parent, _)| old_parent.as_ref() == parent);
    let latest = match (same_parent, last_other) {
        // Reordering: the node already holds one of the slots, so the last one is the end.
        (Some((_, old_position)), last) => {
            last.map_or(*old_position, |last| last.max(*old_position))
        }
        (None, last) => last.map_or(0, |last| last + 1),
    };
    let position = position.unwrap_or(latest).clamp(0, latest);
    match &old {
        Some((old_parent, old_position)) if old_parent.as_ref() == parent => {
            let siblings = others_under::<M>(connection, key, parent);
            if position < *old_position {
                siblings
                    .filter(col(column).ge(position) & col(column).lt(*old_position))
                    .increment(column, 1)
                    .await?;
            } else if position > *old_position {
                siblings
                    .filter(col(column).gt(*old_position) & col(column).le(position))
                    .decrement(column, 1)
                    .await?;
            }
        }
        _ => {
            if let Some((old_parent, old_position)) = &old {
                others_under::<M>(connection, key, old_parent.as_ref())
                    .filter(col(column).gt(*old_position))
                    .decrement(column, 1)
                    .await?;
            }
            others_under::<M>(connection, key, parent)
                .filter(col(column).ge(position))
                .increment(column, 1)
                .await?;
        }
    }
    let parent_value = parent.map(bound::<M>);
    connection
        .table(M::META.table)
        .filter(col(M::META.key.name()).eq(bound::<M>(key)))
        .update(
            Values::new()
                .set(M::PARENT_ID.name(), parent_value)
                .set(column, position),
        )
        .await?;
    Ok(())
}

/// Insert the paths of a new leaf `key`: itself at depth 0, and each ancestor of `parent` (with
/// `parent` itself) one level deeper, as the PHP package's `insertNode`.
async fn insert_paths<M: ClosureTable>(
    connection: &Connection,
    key: &M::Key,
    parent: Option<&M::Key>,
) -> laravel::Result<()> {
    let closure = connection.table(M::CLOSURE_TABLE);
    closure
        .insert(
            Values::new()
                .set(M::ANCESTOR, bound::<M>(key))
                .set(M::DESCENDANT, bound::<M>(key))
                .set(M::DEPTH, 0),
        )
        .await?;
    if let Some(parent) = parent {
        let inherited = db::table(M::CLOSURE_TABLE)
            .select([
                col(M::ANCESTOR).alias(M::ANCESTOR),
                bound::<M>(key).alias(M::DESCENDANT),
                (col(M::DEPTH) + 1).alias(M::DEPTH),
            ])
            .filter(col(M::DESCENDANT).eq(bound::<M>(parent)));
        closure
            .insert_using([M::ANCESTOR, M::DESCENDANT, M::DEPTH], inherited)
            .await?;
    }
    Ok(())
}

/// Detach the subtree of `key` from its old ancestors and attach it under `parent`, as the PHP
/// package's `moveNodeTo`. The paths inside the subtree stay.
async fn move_paths<M: ClosureTable>(
    connection: &Connection,
    key: &M::Key,
    parent: Option<&M::Key>,
) -> laravel::Result<()> {
    let (ancestor, descendant, depth) = (M::ANCESTOR, M::DESCENDANT, M::DEPTH);
    // The subqueries read the closure table through derived tables, because MySQL refuses a
    // `delete` whose subquery reads the table it deletes from.
    let subtree = db::table(db::sub(
        db::table(M::CLOSURE_TABLE)
            .select([col(descendant).alias("d")])
            .filter(col(ancestor).eq(bound::<M>(key))),
        "subtree",
    ))
    .select(["d"]);
    let above = db::table(db::sub(
        db::table(M::CLOSURE_TABLE)
            .select([col(ancestor).alias("a")])
            .filter(col(descendant).eq(bound::<M>(key)))
            .filter(col(ancestor).ne(bound::<M>(key))),
        "above",
    ))
    .select(["a"]);
    connection
        .table(M::CLOSURE_TABLE)
        .filter(col(descendant).is_in(subtree))
        .filter(col(ancestor).is_in(above))
        .delete()
        .await?;

    if let Some(parent) = parent {
        let table = M::CLOSURE_TABLE;
        let paths = db::table(format!("{table} as supertree"))
            .cross_join(format!("{table} as subtree"))
            .select([
                col(format!("supertree.{ancestor}")).alias(ancestor),
                col(format!("subtree.{descendant}")).alias(descendant),
                (col(format!("supertree.{depth}")) + col(format!("subtree.{depth}")) + 1)
                    .alias(depth),
            ])
            .filter(col(format!("supertree.{descendant}")).eq(bound::<M>(parent)))
            .filter(col(format!("subtree.{ancestor}")).eq(bound::<M>(key)));
        connection
            .table(table)
            .insert_using([ancestor, descendant, depth], paths)
            .await?;
    }
    Ok(())
}

/// The most keys one statement of [`delete_subtree`] binds, well under every driver's limit
/// (SQLite's default is 32766).
const DELETE_CHUNK: usize = 500;

/// Delete the descendants of `key`, and `key` too when `with_self`, closing the gap it leaves.
async fn delete_subtree<M: ClosureTable>(
    connection: &Connection,
    key: &M::Key,
    with_self: bool,
) -> laravel::Result<u64> {
    let node = lock_node::<M>(key).await?;
    lock_level::<M>(connection, node.parent_key()).await?;
    let depth = if with_self {
        col(M::DEPTH).ge(0)
    } else {
        col(M::DEPTH).gt(0)
    };
    let doomed: Vec<(M::Key, i64)> = connection
        .table(M::CLOSURE_TABLE)
        .select([M::DESCENDANT, M::DEPTH])
        .filter(col(M::ANCESTOR).eq(bound::<M>(key)))
        .filter(depth)
        .lock_for_update()
        .get::<(M::Key, i64)>()
        .await?;
    let deleted = u64::try_from(doomed.len()).unwrap_or(u64::MAX);
    // In chunks, so no statement binds more values than a driver allows. The paths go first, so
    // no closure row is left pointing at a deleted node whatever the closure table's foreign keys
    // do. Then the nodes go from the deepest level up: every child of a doomed node is doomed and
    // deeper, so it is already gone, the `parent_id` cascade never finds a row (MySQL stops it at
    // 15 levels), and no `parent_id` changes on the way.
    let mut levels: BTreeMap<i64, Vec<Expr>> = BTreeMap::new();
    for (descendant, depth) in &doomed {
        levels
            .entry(*depth)
            .or_default()
            .push(bound::<M>(descendant));
    }
    let keys: Vec<Expr> = doomed
        .iter()
        .map(|(descendant, _)| bound::<M>(descendant))
        .collect();
    for chunk in keys.chunks(DELETE_CHUNK) {
        connection
            .table(M::CLOSURE_TABLE)
            .filter(col(M::DESCENDANT).is_in(chunk.to_vec()))
            .delete()
            .await?;
    }
    for level in levels.values().rev() {
        for chunk in level.chunks(DELETE_CHUNK) {
            connection
                .table(M::META.table)
                .filter(col(M::META.key.name()).is_in(chunk.to_vec()))
                .delete()
                .await?;
        }
    }
    if with_self {
        others_under::<M>(connection, key, node.parent_key())
            .filter(col(M::POSITION.name()).gt(node.position()))
            .decrement(M::POSITION.name(), 1)
            .await?;
    }
    Ok(deleted)
}

type LevelFuture<M> = Pin<Box<dyn Future<Output = laravel::Result<Vec<Node<M>>>> + Send>>;

/// Create one level of a [`NewNode`] list under `parent`, then each node's children.
fn create_level<M: ClosureTable>(
    nodes: Vec<NewNode<M::Create>>,
    parent: Option<M::Key>,
) -> LevelFuture<M>
where
    M::Key: Nullable,
    for<'v> Value<'v>: From<M::Key>,
    <M::Create as IntoFuture>::IntoFuture: Send,
{
    Box::pin(async move {
        let mut created = Vec::with_capacity(nodes.len());
        for node in nodes {
            let model = M::create_node(node.create, parent.clone(), None).await?;
            let children = create_level::<M>(node.children, Some(model.key().clone())).await?;
            created.push(Node { model, children });
        }
        Ok(created)
    })
}
