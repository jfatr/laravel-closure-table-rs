//! Nested trees built from flat lists of nodes.

use crate::ClosureTable;
use serde::Serialize;
use std::collections::HashMap;

/// A node with its children loaded, as [`ClosureTable::tree`] and [`to_tree`] return it.
///
/// It serializes as the model's own fields plus a `children` array, which is how the PHP
/// package's `toTree()` collections render to JSON.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Node<M> {
    /// The node's model.
    #[serde(flatten)]
    pub model: M,
    /// The node's children, ordered by position.
    pub children: Vec<Node<M>>,
}

impl<M: ClosureTable> Node<M> {
    /// The child at `position`, as the PHP collection's `getChildAt`.
    #[must_use]
    pub fn child_at(&self, position: i64) -> Option<&Self> {
        self.children
            .iter()
            .find(|child| child.model.position() == position)
    }

    /// The child with the smallest position.
    #[must_use]
    pub fn first_child(&self) -> Option<&Self> {
        self.children.first()
    }

    /// The child with the largest position.
    #[must_use]
    pub fn last_child(&self) -> Option<&Self> {
        self.children.last()
    }

    /// Whether the node has children loaded.
    #[must_use]
    pub fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    /// The node and every loaded descendant, depth first, parents before their children.
    #[must_use]
    pub fn flatten(&self) -> Vec<&M> {
        let mut models = vec![&self.model];
        // One cursor per open level: memory grows with the depth, not with the widest level.
        let mut pending = vec![self.children.iter()];
        while let Some(children) = pending.last_mut() {
            match children.next() {
                Some(child) => {
                    models.push(&child.model);
                    pending.push(child.children.iter());
                }
                None => {
                    pending.pop();
                }
            }
        }
        models
    }
}

/// Nest `models` by their parent column, as the PHP collection's `toTree()`.
///
/// A model whose parent isn't in the list becomes a top-level node, so the descendants of a
/// node nest under its children. Siblings are ordered by position; models with the same parent
/// and position keep their order in the list.
#[must_use]
pub fn to_tree<M: ClosureTable>(models: Vec<M>) -> Vec<Node<M>> {
    let mut children: HashMap<M::Key, Vec<M>> = HashMap::new();
    let mut tops = Vec::new();
    let keys: std::collections::HashSet<M::Key> = models.iter().map(|m| m.key().clone()).collect();
    for model in models {
        match model.parent_key().filter(|parent| keys.contains(*parent)) {
            Some(parent) => children.entry(parent.clone()).or_default().push(model),
            None => tops.push(model),
        }
    }
    nest(tops, &mut children)
}

fn nest<M: ClosureTable>(
    mut level: Vec<M>,
    children: &mut HashMap<M::Key, Vec<M>>,
) -> Vec<Node<M>> {
    level.sort_by_key(ClosureTable::position);
    level
        .into_iter()
        .map(|model| {
            let below = children.remove(model.key()).unwrap_or_default();
            Node {
                children: nest(below, children),
                model,
            }
        })
        .collect()
}

/// A node to create with its children, for [`ClosureTable::create_tree`], as the arrays the PHP
/// package's `createFromArray` takes.
///
/// `create` is any create of the model, such as `Category::create().name("Books")` or
/// `create!(Category { name: "Books" })`.
#[derive(Debug)]
pub struct NewNode<C> {
    /// The create that inserts the node's row.
    pub create: C,
    /// The node's children, created in order after it.
    pub children: Vec<NewNode<C>>,
}

impl<C> NewNode<C> {
    /// A node without children.
    #[must_use]
    pub fn new(create: C) -> Self {
        Self {
            create,
            children: Vec::new(),
        }
    }

    /// The node with `children` under it.
    #[must_use]
    pub fn children(mut self, children: impl IntoIterator<Item = Self>) -> Self {
        self.children.extend(children);
        self
    }
}
