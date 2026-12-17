//! A connection with a read replica. SQLite only, whatever `POSTGRES_URL` or `MYSQL_URL` say
//! (AGENTS.md, rule 14): the writer and the replica are two files.

mod common;

use common::Entity;
use laravel::Application;
use laravel::config::database::{ConnectionConfig, Endpoint};
use laravel::db;
use laravel_closure_table::ClosureTable;

/// `refresh_node` reads the node from the writer, as laravel-rust's `refresh` does since 0.4: a
/// replica that lags behind would hand back the slot a write just changed.
#[tokio::test]
async fn refresh_node_reads_from_the_writer() -> laravel::Result<()> {
    let base = std::env::temp_dir().join(format!(
        "laravel-closure-table-replicas-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&base)?;
    let app = Application::configure()
        .replace_env(laravel::config::Env::default())
        .with_config({
            let base = base.clone();
            move |config, _| {
                config.app.base_path = base;
                config.database.default = "primary".into();
                let mut primary = ConnectionConfig::new("sqlite://unused/never.sqlite");
                primary.write = Some(Endpoint::new("sqlite://writer.sqlite?mode=rwc"));
                primary.read = Some(Endpoint::new("sqlite://reader.sqlite?mode=rwc"));
                config.database.add_connection("primary", primary);
                for name in ["writer", "reader"] {
                    let url = format!("sqlite://{name}.sqlite?mode=rwc");
                    config
                        .database
                        .add_connection(name, ConnectionConfig::new(url));
                }
            }
        })
        .create();

    // The writer has the node as a child of 1; the replica still has it as a root.
    let result = async {
        app.scope(async || {
            for (name, parent, position) in [("writer", Some(1_i64), 0_i64), ("reader", None, 1)] {
                let connection = db::connection(name)?;
                connection
                    .transaction(async |tx| {
                        laravel_closure_table::create_tree_tables(
                            tx,
                            "entities",
                            "entities_closure",
                            |table| {
                                table.string("title");
                            },
                        )
                        .await
                    })
                    .await?;
                connection
                    .table("entities")
                    .insert(db::values! { id: 1, title: "Root", position: 0 })
                    .await?;
                connection
                    .table("entities")
                    .insert(db::values! {
                        id: 2,
                        title: "Node",
                        parent_id: parent,
                        position: position,
                    })
                    .await?;
            }
            Ok::<_, laravel::Error>(())
        })
        .await?;

        // A new scope has written nothing yet, so plain reads go to the replica.
        app.scope(async || {
            let mut node = Entity::find_or_fail(2).await?;
            assert_eq!(node.parent_id, None, "plain reads hit the replica");
            node.refresh_node().await?;
            assert_eq!((node.parent_id, node.position), (Some(1), 0));
            Ok::<_, laravel::Error>(())
        })
        .await
    }
    .await;
    std::fs::remove_dir_all(&base)?;
    result
}
