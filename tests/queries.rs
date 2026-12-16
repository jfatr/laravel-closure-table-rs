//! Reading the tree: ancestors, descendants, children, siblings and nested trees. Ported from
//! the PHP package's `AncestorTests`, `DescendantTests`, `ChildQueryTests`, `SiblingQueryTests`
//! and `TreeTests`.

mod common;
use common::*;
use laravel_closure_table::{ClosureTable, Node, to_tree};

#[tokio::test]
async fn the_seeded_fixture_is_a_consistent_tree() {
    app()
        .scope(async || {
            assert_consistent().await;
            assert_eq!(closure_rows_of(12).await, 4);
        })
        .await;
}

#[tokio::test]
async fn ancestors_and_descendants_follow_the_closure_table() {
    app()
        .scope(async || {
            let leaf = find(12).await;
            assert_eq!(
                sorted(ids(&leaf.ancestors().get().await.unwrap())),
                [9, 10, 11]
            );
            assert_eq!(
                sorted(ids(&leaf.ancestors_with_self().get().await.unwrap())),
                [9, 10, 11, 12]
            );
            assert_eq!(leaf.ancestors().count().await.unwrap(), 3);
            assert_eq!(leaf.depth().await.unwrap(), 3);

            let root = find(9).await;
            assert_eq!(
                sorted(ids(&root.descendants().get().await.unwrap())),
                [10, 11, 12, 13, 14, 15]
            );
            assert_eq!(root.descendants_with_self().count().await.unwrap(), 7);
            assert_eq!(root.depth().await.unwrap(), 0);
            assert_eq!(find(1).await.descendants().count().await.unwrap(), 0);

            assert_eq!(
                sorted(ids(&Entity::descendants_of(&10).get().await.unwrap())),
                [11, 12]
            );
            assert_eq!(
                sorted(ids(&Entity::ancestors_with_self_of(&11)
                    .get()
                    .await
                    .unwrap())),
                [9, 10, 11]
            );

            assert!(root.is_ancestor_of(&12).await.unwrap());
            assert!(!root.is_ancestor_of(&9).await.unwrap());
            assert!(leaf.is_descendant_of(&9).await.unwrap());
            assert!(!leaf.is_descendant_of(&13).await.unwrap());
        })
        .await;
}

#[tokio::test]
async fn scopes_combine_with_the_model_query_builder() {
    app()
        .scope(async || {
            let root = find(9).await;
            let titled = root
                .descendants()
                .filter(Entity::title.eq("Entity 14"))
                .get()
                .await
                .unwrap();
            assert_eq!(ids(&titled), [14]);
        })
        .await;
}

#[tokio::test]
async fn children_are_ordered_by_position() {
    app()
        .scope(async || {
            let root = find(9).await;
            assert_eq!(ids(&root.children().get().await.unwrap()), [10, 13, 14, 15]);
            assert_eq!(root.children().count().await.unwrap(), 4);
            assert!(root.has_children().await.unwrap());
            assert!(!find(15).await.has_children().await.unwrap());

            assert_eq!(root.child_at(2).first().await.unwrap().unwrap().id, 14);
            assert_eq!(root.first_child().first().await.unwrap().unwrap().id, 10);
            assert_eq!(root.last_child().first().await.unwrap().unwrap().id, 15);
            assert!(root.child_at(10).first().await.unwrap().is_none());
            assert_eq!(
                ids(&root.children_range(1, Some(2)).get().await.unwrap()),
                [13, 14]
            );
            assert_eq!(
                ids(&root.children_range(2, None).get().await.unwrap()),
                [14, 15]
            );
        })
        .await;
}

#[tokio::test]
async fn parents_and_roots() {
    app()
        .scope(async || {
            let child = find(10).await;
            assert!(!child.is_root());
            assert_eq!(child.parent().first().await.unwrap().unwrap().id, 9);
            let root = find(9).await;
            assert!(root.is_root());
            assert!(root.parent().first().await.unwrap().is_none());
            assert_eq!(
                ids(&Entity::roots().get().await.unwrap()),
                [1, 2, 3, 4, 5, 6, 7, 8, 9]
            );
        })
        .await;
}

#[tokio::test]
async fn siblings_share_the_parent_and_exclude_the_node() {
    app()
        .scope(async || {
            let node = find(13).await;
            assert_eq!(ids(&node.siblings().get().await.unwrap()), [10, 14, 15]);
            assert_eq!(ids(&node.neighbors().get().await.unwrap()), [10, 14]);
            assert_eq!(ids(&node.prev_siblings().get().await.unwrap()), [10]);
            assert_eq!(ids(&node.next_siblings().get().await.unwrap()), [14, 15]);
            assert_eq!(node.prev_sibling().first().await.unwrap().unwrap().id, 10);
            assert_eq!(node.next_sibling().first().await.unwrap().unwrap().id, 14);
            assert_eq!(node.sibling_at(3).first().await.unwrap().unwrap().id, 15);
            assert_eq!(node.first_sibling().first().await.unwrap().unwrap().id, 10);
            assert_eq!(node.last_sibling().first().await.unwrap().unwrap().id, 15);
            assert_eq!(
                ids(&node.siblings_range(2, None).get().await.unwrap()),
                [14, 15]
            );
            assert!(
                node.sibling_at(1).first().await.unwrap().is_none(),
                "itself"
            );

            let root = find(1).await;
            assert_eq!(root.siblings().count().await.unwrap(), 8);
            assert!(root.prev_sibling().first().await.unwrap().is_none());
            assert_eq!(ids(&root.neighbors().get().await.unwrap()), [2]);
        })
        .await;
}

#[tokio::test]
async fn the_tree_nests_every_node_under_its_parent() {
    app()
        .scope(async || {
            let tree = Entity::tree().await.unwrap();
            assert_eq!(
                tree.iter().map(|node| node.model.id).collect::<Vec<_>>(),
                [1, 2, 3, 4, 5, 6, 7, 8, 9]
            );
            let nine = &tree[8];
            assert_eq!(
                nine.children
                    .iter()
                    .map(|node| node.model.id)
                    .collect::<Vec<_>>(),
                [10, 13, 14, 15]
            );
            assert_eq!(
                nine.child_at(0).unwrap().children[0].children[0].model.id,
                12
            );
            assert_eq!(nine.last_child().unwrap().model.id, 15);
            assert_eq!(
                nine.flatten()
                    .iter()
                    .map(|entity| entity.id)
                    .collect::<Vec<_>>(),
                [9, 10, 11, 12, 13, 14, 15]
            );

            let json = serde_json::to_value(nine).unwrap();
            assert_eq!(json["id"], 9);
            assert_eq!(json["children"][0]["children"][0]["title"], "Entity 11");
        })
        .await;
}

#[tokio::test]
async fn flattening_a_deep_tree_does_not_recurse() {
    const DEPTH: i64 = 10_000;
    app()
        .scope(async || {
            let seed = find(1).await.without_relations();
            // Built deepest first, so the chain needs no recursion either.
            let mut chain: Option<Node<Entity>> = None;
            for id in (0..DEPTH).rev() {
                let mut model = seed.without_relations();
                model.id = id;
                model.parent_id = id.checked_sub(1);
                chain = Some(Node {
                    model,
                    children: chain.into_iter().collect(),
                });
            }
            let mut chain = chain.unwrap();

            // A recursive flatten overflows this stack at this depth.
            let flattened = std::thread::scope(|scope| {
                std::thread::Builder::new()
                    .stack_size(64 * 1024)
                    .spawn_scoped(scope, || {
                        chain
                            .flatten()
                            .iter()
                            .map(|entity| entity.id)
                            .collect::<Vec<_>>()
                    })
                    .unwrap()
                    .join()
                    .unwrap()
            });
            assert_eq!(flattened, (0..DEPTH).collect::<Vec<_>>());

            // The derived drop of a node is recursive: take the chain apart level by level.
            while let Some(child) = chain.children.pop() {
                chain = child;
            }
        })
        .await;
}

#[tokio::test]
async fn subtrees_nest_under_the_top_of_the_query() {
    app()
        .scope(async || {
            let root = find(9).await;
            let descendants = root.descendants_tree().await.unwrap();
            assert_eq!(
                descendants
                    .iter()
                    .map(|node| node.model.id)
                    .collect::<Vec<_>>(),
                [10, 13, 14, 15]
            );
            assert_eq!(descendants[0].children[0].model.id, 11);

            let ancestors = find(12).await.ancestors_tree().await.unwrap();
            assert_eq!(ancestors.len(), 1);
            assert_eq!(ancestors[0].model.id, 9);
            assert_eq!(ancestors[0].children[0].children[0].model.id, 11);

            let partial = Entity::tree_of(Entity::query().filter(Entity::id.is_in([10, 12, 13])))
                .await
                .unwrap();
            assert_eq!(
                partial.iter().map(|node| node.model.id).collect::<Vec<_>>(),
                [10, 12, 13],
                "a node whose parent is left out becomes a top-level node"
            );

            let flat = Entity::descendants_with_self_of(&10).get().await.unwrap();
            let nested = to_tree(flat);
            assert_eq!(nested[0].children[0].children[0].model.id, 12);
        })
        .await;
}
