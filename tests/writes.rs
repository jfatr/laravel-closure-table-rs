//! Creating, moving and deleting nodes. Ported from the PHP package's `MovementTests`,
//! `PositioningTests`, `ChildManipulationTests`, `SiblingManipulationTests` and
//! `ConstructionTests`; every test also checks that the closure table matches `parent_id` and
//! that positions stay contiguous.

mod common;
use common::*;
use laravel::db::{self, col};
use laravel_closure_table::{ClosureTable, Error, NewNode};

fn tree_error(error: &laravel::Error) -> Option<&Error> {
    error.downcast_ref::<Error>()
}

// ---------------------------------------------------------------------------------------------
// Creation
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_new_node_gets_its_own_path_and_its_parents_paths() {
    app()
        .scope(async || {
            let node = create("New", Some(11)).await.unwrap();
            assert_eq!((node.parent_id, node.position), (Some(11), 1));
            let rows: Vec<_> = closure_rows()
                .await
                .into_iter()
                .filter(|(_, descendant, _)| *descendant == node.id)
                .collect();
            assert_eq!(
                rows,
                [
                    (9, node.id, 3),
                    (10, node.id, 2),
                    (11, node.id, 1),
                    (node.id, node.id, 0)
                ]
            );
            assert_eq!(node.depth().await.unwrap(), 3);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn creating_at_a_position_shifts_the_siblings_after_it() {
    app()
        .scope(async || {
            let node = Entity::create_node(Entity::create().title("Inserted"), Some(9), Some(1))
                .await
                .unwrap();
            assert_eq!(node.position, 1);
            assert_eq!(
                ids(&find(9).await.children().get().await.unwrap()),
                [10, node.id, 13, 14, 15]
            );
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn creating_clamps_the_position_to_the_siblings() {
    app()
        .scope(async || {
            let last = Entity::create_node(Entity::create().title("Far"), Some(9), Some(100))
                .await
                .unwrap();
            assert_eq!(last.position, 4);
            let first = Entity::create_node(Entity::create().title("Neg"), Some(9), Some(-3))
                .await
                .unwrap();
            assert_eq!(first.position, 0);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn the_values_a_create_gives_the_tree_columns_are_replaced() {
    app()
        .scope(async || {
            let node = Entity::create_node(
                Entity::create()
                    .title("Liar")
                    .parent_id(Some(1))
                    .position(42),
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
async fn creating_under_a_missing_parent_writes_nothing() {
    app()
        .scope(async || {
            let before = slots().await;
            let error = Entity::create_node(Entity::create().title("Orphan"), Some(999), None)
                .await
                .unwrap_err();
            assert_eq!(
                tree_error(&error),
                Some(&Error::ParentNotFound("999".into()))
            );
            assert_eq!(slots().await, before);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn create_tree_creates_nested_nodes_in_order() {
    empty_app()
        .scope(async || {
            let created = Entity::create_tree(
                vec![
                    NewNode::new(Entity::create().title("Books")).children([
                        NewNode::new(Entity::create().title("Fiction"))
                            .children([NewNode::new(Entity::create().title("Fantasy"))]),
                        NewNode::new(Entity::create().title("Science")),
                    ]),
                    NewNode::new(Entity::create().title("Music")),
                ],
                None,
            )
            .await
            .unwrap();
            assert_eq!(created.len(), 2);
            assert_eq!(created[0].children[0].children[0].model.title, "Fantasy");
            assert_eq!(created[0].children[1].model.position, 1);
            assert_eq!(created[1].model.position, 1);

            let tree = Entity::tree().await.unwrap();
            assert_eq!(tree, created);
            assert_consistent().await;
        })
        .await;
}

// ---------------------------------------------------------------------------------------------
// Moving
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn moving_under_itself_or_a_descendant_is_refused() {
    app()
        .scope(async || {
            let before = (slots().await, closure_rows().await);
            let mut node = find(9).await;
            let error = node.move_to(Some(0), Some(9)).await.unwrap_err();
            assert_eq!(tree_error(&error), Some(&Error::MoveUnderSelf));
            let error = node.move_to(Some(0), Some(12)).await.unwrap_err();
            assert_eq!(tree_error(&error), Some(&Error::MoveUnderDescendant));
            let error = node.move_to(Some(0), Some(404)).await.unwrap_err();
            assert_eq!(
                tree_error(&error),
                Some(&Error::ParentNotFound("404".into()))
            );
            assert_eq!((slots().await, closure_rows().await), before);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn move_to_puts_the_node_under_the_parent() {
    app()
        .scope(async || {
            let mut child = find(2).await;
            child.move_to(Some(0), Some(1)).await.unwrap();
            assert_eq!((child.parent_id, child.position), (Some(1), 0));
            assert_eq!(child.parent().first().await.unwrap().unwrap().id, 1);
            // The roots after 2 move up to close the gap.
            assert_eq!(find(3).await.position, 1);
            assert_eq!(find(9).await.position, 7);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn moving_within_the_same_parent_reorders_the_siblings() {
    app()
        .scope(async || {
            let mut node = find(15).await;
            node.move_to(Some(1), Some(9)).await.unwrap();
            assert_eq!(node.position, 1);
            assert_eq!(
                ids(&find(9).await.children().get().await.unwrap()),
                [10, 15, 13, 14]
            );

            let mut node = find(10).await;
            node.move_to(Some(2), Some(9)).await.unwrap();
            assert_eq!(
                ids(&find(9).await.children().get().await.unwrap()),
                [15, 13, 10, 14]
            );

            node.move_to(None, Some(9)).await.unwrap();
            assert_eq!(node.position, 3, "None moves after the last sibling");
            assert_eq!(
                ids(&find(9).await.children().get().await.unwrap()),
                [15, 13, 14, 10]
            );
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn moving_a_node_to_another_ancestor_rewrites_its_paths() {
    app()
        .scope(async || {
            let mut node = find(1).await;
            node.move_to(Some(0), Some(2)).await.unwrap();
            assert_eq!(closure_rows_of(2).await, 1);
            assert_eq!(closure_rows_of(1).await, 2);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn moving_a_subtree_carries_its_descendants() {
    app()
        .scope(async || {
            // 10 > 11 > 12 moves from under 9 to under 13.
            let mut node = find(10).await;
            node.move_to(Some(0), Some(13)).await.unwrap();

            assert_eq!(
                sorted(ids(&find(12).await.ancestors().get().await.unwrap())),
                [9, 10, 11, 13]
            );
            assert_eq!(find(12).await.depth().await.unwrap(), 4);
            assert_eq!(
                sorted(ids(&find(13).await.descendants().get().await.unwrap())),
                [10, 11, 12]
            );
            assert_eq!(
                ids(&find(9).await.children().get().await.unwrap()),
                [13, 14, 15]
            );
            assert!(
                rows_between(10, 12).await.contains(&(10, 12, 2)),
                "inner paths stay"
            );
            assert_consistent().await;

            // And up again to the root level, between 1 and 2.
            node.make_root(Some(1)).await.unwrap();
            assert!(node.is_root());
            assert_eq!(find(12).await.depth().await.unwrap(), 2);
            assert_eq!(
                sorted(ids(&find(9).await.descendants().get().await.unwrap())),
                [13, 14, 15]
            );
            assert_eq!(
                ids(&Entity::roots().get().await.unwrap()),
                [1, 10, 2, 3, 4, 5, 6, 7, 8, 9]
            );
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn moving_into_deep_nesting_and_back_to_the_root() {
    app()
        .scope(async || {
            for (node, parent) in [(1, 2), (2, 3), (3, 4), (4, 5)] {
                find(node)
                    .await
                    .move_to(Some(0), Some(parent))
                    .await
                    .unwrap();
                assert_consistent().await;
            }
            assert_eq!(closure_rows_of(2).await, 4);
            assert_eq!(closure_rows_of(1).await, 5);

            find(1).await.move_to(Some(0), None).await.unwrap();
            assert_eq!(closure_rows_of(1).await, 1);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn move_to_uses_the_stored_slot_not_a_stale_struct() {
    app()
        .scope(async || {
            let mut stale = find(14).await;
            find(15).await.move_to(Some(0), Some(9)).await.unwrap();
            // `stale` still says position 2, but the row is at 3 now.
            stale.move_to(Some(0), Some(9)).await.unwrap();
            assert_eq!(
                ids(&find(9).await.children().get().await.unwrap()),
                [14, 15, 10, 13]
            );
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn add_child_and_add_children_append_or_insert() {
    app()
        .scope(async || {
            let parent = find(1).await;
            let mut child = find(2).await;
            parent.add_child(&mut child, None).await.unwrap();
            assert_eq!((child.parent_id, child.position), (Some(1), 0));

            let mut more = vec![find(3).await, find(4).await];
            parent.add_children(&mut more, Some(0)).await.unwrap();
            assert_eq!(ids(&parent.children().get().await.unwrap()), [3, 4, 2]);
            assert_eq!(more[1].position, 1);

            let mut last = vec![find(5).await];
            parent.add_children(&mut last, None).await.unwrap();
            assert_eq!(ids(&parent.children().get().await.unwrap()), [3, 4, 2, 5]);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn add_children_rolls_back_every_move_when_one_fails() {
    app()
        .scope(async || {
            let before = (slots().await, closure_rows().await);
            let parent = find(10).await;
            let mut children = vec![find(1).await, find(9).await];
            let error = parent.add_children(&mut children, None).await.unwrap_err();
            assert_eq!(tree_error(&error), Some(&Error::MoveUnderDescendant));
            assert_eq!((slots().await, closure_rows().await), before);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn add_sibling_moves_next_to_the_node_and_refreshes_it() {
    app()
        .scope(async || {
            let mut node = find(13).await;
            let mut sibling = find(1).await;
            node.add_sibling(&mut sibling, Some(0)).await.unwrap();
            assert_eq!((sibling.parent_id, sibling.position), (Some(9), 0));
            assert_eq!(node.position, 2, "13 shifted after the insert");
            assert_eq!(
                ids(&find(9).await.children().get().await.unwrap()),
                [1, 10, 13, 14, 15]
            );
            assert_consistent().await;
        })
        .await;
}

// ---------------------------------------------------------------------------------------------
// Deleting
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn delete_subtree_removes_the_descendants_and_their_paths() {
    app()
        .scope(async || {
            let node = find(10).await;
            assert_eq!(node.delete_subtree(false).await.unwrap(), 2);
            assert!(Entity::find(11).await.unwrap().is_none());
            assert!(Entity::find(12).await.unwrap().is_none());
            assert_eq!(find(10).await.position, 0);
            assert_consistent().await;

            assert_eq!(find(9).await.delete_subtree(true).await.unwrap(), 5);
            assert_eq!(Entity::query().count().await.unwrap(), 8);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn deleting_a_node_closes_the_gap_among_its_siblings() {
    app()
        .scope(async || {
            find(13).await.delete_subtree(true).await.unwrap();
            assert_eq!(
                ids(&find(9).await.children().get().await.unwrap()),
                [10, 14, 15]
            );
            assert_eq!(find(15).await.position, 2);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn remove_child_and_remove_children_by_position() {
    app()
        .scope(async || {
            let root = find(9).await;
            assert_eq!(root.remove_child(0).await.unwrap(), 3, "10 with 11 and 12");
            assert_eq!(ids(&root.children().get().await.unwrap()), [13, 14, 15]);
            assert_eq!(root.remove_child(7).await.unwrap(), 0);

            assert_eq!(root.remove_children(0, Some(1)).await.unwrap(), 2);
            assert_eq!(ids(&root.children().get().await.unwrap()), [15]);
            assert_eq!(find(15).await.position, 0);
            assert_consistent().await;

            let error = root.remove_children(3, Some(1)).await.unwrap_err();
            assert_eq!(
                tree_error(&error),
                Some(&Error::EmptyRange { from: 3, to: 1 })
            );
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn deleting_a_row_directly_cascades_to_its_subtree() {
    app()
        .scope(async || {
            find(10).await.delete().await.unwrap();
            assert!(Entity::find(12).await.unwrap().is_none());
            assert_eq!(closure_rows_of(12).await, 0);
            // The delete goes around the crate: the paths follow the cascade, but the siblings
            // keep their positions, leaving the gap the README warns about.
            assert_paths_consistent().await;
            let positions: Vec<i64> = find(9)
                .await
                .children()
                .get()
                .await
                .unwrap()
                .iter()
                .map(|child| child.position)
                .collect();
            assert_eq!(positions, [1, 2, 3]);
        })
        .await;
}

#[tokio::test]
async fn delete_subtree_removes_a_chain_deeper_than_mysqls_cascade_limit() {
    empty_app()
        .scope(async || {
            let root = create("Root", None).await.unwrap();
            let mut parent = root.id;
            for level in 1..=20 {
                parent = create(&format!("Level {level}"), Some(parent))
                    .await
                    .unwrap()
                    .id;
            }
            assert_eq!(root.delete_subtree(true).await.unwrap(), 21);
            assert_eq!(Entity::query().count().await.unwrap(), 0);
            assert!(closure_rows().await.is_empty());
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn delete_subtree_removes_more_children_than_one_statement_binds() {
    empty_app()
        .scope(async || {
            let root = create("Root", None).await.unwrap();
            let sibling = create("Sibling", None).await.unwrap();
            for index in 0..501 {
                create(&format!("Child {index}"), Some(root.id))
                    .await
                    .unwrap();
            }
            assert_eq!(root.delete_subtree(false).await.unwrap(), 501);
            assert_eq!(
                ids(&Entity::query().order_by("id").get().await.unwrap()),
                [root.id, sibling.id]
            );
            assert_eq!(closure_rows_of(root.id).await, 1);
            assert_consistent().await;
        })
        .await;
}

#[tokio::test]
async fn delete_subtree_never_turns_the_doomed_nodes_into_roots() {
    empty_app()
        .scope(async || {
            let root = create("Root", None).await.unwrap();
            let leaf = create("Leaf 1", Some(root.id)).await.unwrap();
            create("Leaf 2", Some(leaf.id)).await.unwrap();
            assert_eq!(root.delete_subtree(true).await.unwrap(), 3);
            assert_eq!(Entity::query().count().await.unwrap(), 0);
            assert_consistent().await;
        })
        .await;
}

async fn rows_between(ancestor: i64, descendant: i64) -> Vec<(i64, i64, i64)> {
    db::table("entities_closure")
        .select(["ancestor", "descendant", "depth"])
        .filter(col("ancestor").eq(ancestor) & col("descendant").eq(descendant))
        .get()
        .await
        .unwrap()
}
