//! Writes at the edges of their contract: values the crate promises to replace, positions at the
//! limit of `i64`, and the caller's structs after a batch rolls back.

mod common;
use common::*;
use laravel_closure_table::{ClosureTable, Error};

fn tree_error(error: &laravel::Error) -> Option<&Error> {
    error.downcast_ref::<Error>()
}

#[tokio::test]
async fn a_missing_parent_given_by_the_create_is_replaced_before_the_insert() {
    app()
        .scope(async || {
            let node = Entity::create_node(
                Entity::create().title("Liar").parent_id(Some(999)),
                None,
                None,
            )
            .await
            .unwrap();
            assert_eq!((node.parent_id, node.position), (None, 9));
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn a_create_that_also_creates_children_is_refused_and_writes_nothing() {
    app()
        .scope(async || {
            let before = (slots().await, closure_rows().await);
            let create = Entity::create()
                .title("Parent")
                .kids([Entity::create().title("Kid")]);
            let error = Entity::create_node(create, None, None).await.unwrap_err();
            assert_eq!(tree_error(&error), Some(&Error::NestedChildren));
            assert_eq!((slots().await, closure_rows().await), before);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn add_children_leaves_the_callers_structs_as_stored_when_it_rolls_back() {
    app()
        .scope(async || {
            let parent = find(10).await;
            let mut children = vec![find(1).await, find(9).await];
            let error = parent.add_children(&mut children, None).await.unwrap_err();
            assert_eq!(tree_error(&error), Some(&Error::MoveUnderDescendant));
            assert_eq!(children[0], find(1).await);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn add_children_from_the_largest_position_appends_without_overflowing() {
    app()
        .scope(async || {
            let parent = find(9).await;
            let mut children = vec![find(1).await, find(2).await];
            parent
                .add_children(&mut children, Some(i64::MAX))
                .await
                .unwrap();
            assert_eq!(
                ids(&parent.children().get().await.unwrap()),
                [10, 13, 14, 15, 1, 2]
            );
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn a_position_given_by_the_create_is_replaced_before_the_insert() {
    app()
        .scope(async || {
            let node = Entity::create_node(
                Entity::create().title("Early").position(-5),
                Some(9),
                Some(0),
            )
            .await
            .unwrap();
            assert_eq!((node.parent_id, node.position), (Some(9), 0));
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn a_create_through_the_parent_relation_still_lands_where_asked() {
    app()
        .scope(async || {
            let create = find(9).await.kids().create().title("Moved");
            let node = Entity::create_node(create, None, Some(0)).await.unwrap();
            assert_eq!((node.parent_id, node.position), (None, 0));
            assert_eq!(node.depth().await.unwrap(), 0);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn add_children_returns_the_final_slots_after_later_moves_shift_them() {
    app()
        .scope(async || {
            let parent = find(9).await;
            let mut children = vec![find(15).await, find(10).await];
            parent.add_children(&mut children, None).await.unwrap();
            assert_eq!(children[0], find(15).await);
            assert_eq!(children[1], find(10).await);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn removing_a_child_of_a_deleted_node_removes_nothing() {
    app()
        .scope(async || {
            let node = find(10).await;
            node.delete_subtree(true).await.unwrap();
            assert_eq!(node.remove_child(0).await.unwrap(), 0);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn add_sibling_leaves_the_callers_structs_as_stored_when_it_rolls_back() {
    app()
        .scope(async || {
            let mut node = find(13).await;
            let mut sibling = find(1).await;
            node.delete_subtree(true).await.unwrap();
            let before = (slots().await, closure_rows().await);
            let stored = (node.clone(), find(1).await);
            assert!(node.add_sibling(&mut sibling, Some(0)).await.is_err());
            assert_eq!((slots().await, closure_rows().await), before);
            assert_eq!((node, sibling), stored);
            assert_consistent().await;
        })
        .await;
}
