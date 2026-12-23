//! laravel-rust 0.5 runs a query again when its connection drops, except inside a transaction. A
//! tree write is several statements that build on each other, so none of them may run twice.
//!
//! Two checks: every query of a write joins the write's transaction (on any database), and a
//! connection lost at any point of a write leaves the tree as it was, or as the whole write leaves
//! it. The second needs a server, because SQLite has no connection to lose: it uses the database
//! `POSTGRES_URL` or `MYSQL_URL` names, and says `SKIPPED` without one.

mod common;

use common::*;
use laravel::Application;
use laravel::db;
use laravel_closure_table::{ClosureTable, NewNode};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---------------------------------------------------------------------------------------------
// Every query joins the transaction
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn every_query_of_a_write_joins_its_transaction() {
    app()
        .scope(async || {
            let queries: Arc<Mutex<Vec<(String, bool)>>> = Arc::default();
            let heard = Arc::clone(&queries);
            db::default_connection().unwrap().listen(move |query| {
                lock(&heard).push((query.sql.clone(), query.joined_transaction));
            });
            // The queries since the last check, without the ones that begin and end a level.
            let check = |write: &str| {
                let queries = std::mem::take(&mut *lock(&queries));
                let levels = ["BEGIN", "COMMIT", "SAVEPOINT", "RELEASE", "ROLLBACK"];
                let (levels, queries): (Vec<_>, Vec<_>) = queries
                    .into_iter()
                    .partition(|(sql, _)| levels.iter().any(|level| sql.starts_with(level)));
                assert!(!levels.is_empty(), "{write} began no transaction");
                assert!(!queries.is_empty(), "{write} ran no queries");
                for (sql, joined) in queries {
                    assert!(joined, "{write} ran `{sql}` outside its transaction");
                }
            };

            let (mut one, mut nine, mut thirteen) = (find(1).await, find(9).await, find(13).await);
            let mut children = vec![find(2).await, find(3).await];
            lock(&queries).clear();

            create("New", Some(9)).await.unwrap();
            check("create_node");
            let tree = NewNode::new(Entity::create().title("Top"))
                .children([NewNode::new(Entity::create().title("Below"))]);
            Entity::create_tree(vec![tree], None).await.unwrap();
            check("create_tree");
            one.move_to(Some(0), Some(10)).await.unwrap();
            check("move_to");
            nine.add_children(&mut children, None).await.unwrap();
            check("add_children");
            thirteen.add_sibling(&mut one, None).await.unwrap();
            check("add_sibling");
            nine.remove_child(0).await.unwrap();
            check("remove_child");
            nine.make_root(Some(0)).await.unwrap();
            check("make_root");
            nine.delete_subtree(true).await.unwrap();
            check("delete_subtree");
            assert_consistent().await;
        })
        .await;
}

// ---------------------------------------------------------------------------------------------
// A connection lost at each message of a write
// ---------------------------------------------------------------------------------------------

/// A proxy in front of the database server that can lose a reply: the server runs what it was
/// sent, and the connection closes before the client hears about it.
#[derive(Clone, Default)]
struct Proxy(Arc<Mutex<Fault>>);

#[derive(Default)]
struct Fault {
    /// The message whose reply [`Proxy::arm`] will lose, from 1.
    planned: Option<usize>,
    /// How many messages go through before the reply to one is lost.
    countdown: Option<usize>,
    /// The message whose reply was lost.
    lost: Option<Vec<u8>>,
}

impl Proxy {
    /// Lose the reply to the `message`th message the client sends after [`arm`](Self::arm).
    fn plan(&self, message: Option<usize>) {
        *lock(&self.0) = Fault {
            planned: message,
            ..Fault::default()
        };
    }

    /// Start counting messages: what the test read before this isn't part of the write.
    fn arm(&self) {
        let mut fault = lock(&self.0);
        fault.countdown = fault.planned.take();
    }

    /// The message whose reply was lost, if the write sent that many, and stop counting.
    fn lost(&self) -> Option<String> {
        let mut fault = lock(&self.0);
        fault.countdown = None;
        let lost = fault.lost.take()?;
        Some(String::from_utf8_lossy(&lost).into_owned())
    }

    /// Whether the reply to `sent` is the one to lose.
    fn loses(&self, sent: &[u8]) -> bool {
        let mut fault = lock(&self.0);
        let Some(countdown) = &mut fault.countdown else {
            return false;
        };
        *countdown -= 1;
        if *countdown > 0 {
            return false;
        }
        fault.countdown = None;
        fault.lost = Some(sent.to_vec());
        true
    }

    async fn serve(self, mut client: TcpStream, server: String) -> std::io::Result<()> {
        let mut server = TcpStream::connect(server).await?;
        let (mut from_client, mut from_server) = (vec![0; 65536], vec![0; 65536]);
        loop {
            tokio::select! {
                read = client.read(&mut from_client) => {
                    let sent = &from_client[..read?];
                    if sent.is_empty() {
                        return Ok(());
                    }
                    let loses = self.loses(sent);
                    server.write_all(sent).await?;
                    if loses {
                        // The server replies once it has run the message, a commit included.
                        tokio::time::timeout(Duration::from_secs(10), server.read(&mut from_server))
                            .await
                            .expect("the server replies to every message")?;
                        return Ok(());
                    }
                }
                read = server.read(&mut from_server) => {
                    let replied = &from_server[..read?];
                    if replied.is_empty() {
                        return Ok(());
                    }
                    client.write_all(replied).await?;
                }
            }
        }
    }
}

/// `url` pointed at `port` on this machine without TLS, which would hide the messages from the
/// proxy, and the server it named.
fn through(url: &str, port: u16) -> (String, String) {
    let mysql = url.starts_with("mysql");
    let start = url.find("://").expect("a URL") + 3;
    let end = url[start..].find('/').map_or(url.len(), |at| start + at);
    let host = url[start..end]
        .rfind('@')
        .map_or(start, |at| start + at + 1);
    let mut server = url[host..end].to_owned();
    if !server.contains(':') {
        server.push_str(if mysql { ":3306" } else { ":5432" });
    }
    let path = url[end..].split('?').next().unwrap_or_default();
    let plain = if mysql {
        "ssl-mode=disabled"
    } else {
        "sslmode=disable"
    };
    (
        format!("{}127.0.0.1:{port}{path}?{plain}", &url[..host]),
        server,
    )
}

/// One test at a time: they share the server's database.
static DATABASE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The tree each run of a write starts from:
///
/// ```text
/// 1 > 2 > 3
/// 1 > 4, 1 > 5
/// 6
/// ```
async fn plant() -> laravel::Result<()> {
    db::table("entities_closure").delete().await?;
    db::table("entities").delete().await?;
    for (id, parent) in [
        (1, None),
        (2, Some(1)),
        (3, Some(2)),
        (4, Some(1)),
        (5, Some(1)),
        (6, None),
    ] {
        let create = Entity::create().id(id).title(format!("Entity {id}"));
        Entity::create_node(create, parent, None).await?;
    }
    Ok(())
}

/// Run `write` once per message it sends, losing the reply to that message, and check that the
/// tree is then as it was or as the whole write leaves it, and that the write says which.
///
/// `write` reads the nodes it needs, calls [`Proxy::arm`], and then writes.
async fn assert_survives_lost_connections(write: impl AsyncFn(&Proxy) -> laravel::Result<()>) {
    let Ok(url) = std::env::var("POSTGRES_URL").or_else(|_| std::env::var("MYSQL_URL")) else {
        eprintln!("SKIPPED: set POSTGRES_URL or MYSQL_URL to lose a server's connection");
        return;
    };
    let _database = DATABASE.lock().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (proxied, server) = through(&url, listener.local_addr().unwrap().port());
    let proxy = Proxy::default();
    let serving = proxy.clone();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            tokio::spawn(serving.clone().serve(client, server.clone()));
        }
    });

    // No `refresh_database`: it runs the test in a transaction, where nothing is ever repeated.
    let app = Application::configure()
        .for_testing("./")
        .with_env(
            "DB_CONNECTION",
            if url.starts_with("mysql") {
                "mysql"
            } else {
                "pgsql"
            },
        )
        .with_env("DATABASE_URL", proxied)
        .create();
    app.scope(async || {
        db::transaction(async |tx| {
            tx.schema().drop_if_exists("entities_closure").await?;
            tx.schema().drop_if_exists("entities").await?;
            laravel_closure_table::create_tree_tables(tx, "entities", "entities_closure", |table| {
                table.string("title");
            })
            .await
        })
        .await
        .unwrap();

        plant().await.unwrap();
        let before = (slots().await, closure_rows().await);
        proxy.plan(None);
        write(&proxy).await.unwrap();
        assert_consistent().await;
        let after = (slots().await, closure_rows().await);
        assert_ne!(before, after, "the write changes the tree");
        plant().await.unwrap();

        let (mut begins, mut commits, mut rollbacks) = (0, 0, 0);
        for message in 1.. {
            proxy.plan(Some(message));
            let result = write(&proxy).await;
            let Some(lost) = proxy.lost() else {
                result.unwrap();
                break;
            };
            let stored = (slots().await, closure_rows().await);
            assert_consistent().await;
            match result {
                // Nothing had run yet, so the framework begins again on a new connection.
                Ok(()) => {
                    assert!(lost.contains("BEGIN"), "message {message} repeated: {lost}");
                    assert_eq!(stored, after, "message {message}: {lost}");
                    begins += 1;
                    plant().await.unwrap();
                }
                Err(error) => {
                    assert!(
                        db::is_lost_connection(&error),
                        "message {message}, {lost}: {error:?}"
                    );
                    if lost.contains("COMMIT") {
                        assert_eq!(stored, after, "the server committed");
                        commits += 1;
                        plant().await.unwrap();
                    } else {
                        assert_eq!(stored, before, "message {message}: {lost}");
                        rollbacks += 1;
                    }
                }
            }
        }
        assert_eq!((begins, commits), (1, 1), "one transaction");
        assert!(
            rollbacks > 5,
            "only {rollbacks} messages in the transaction"
        );
    })
    .await;
}

#[tokio::test]
async fn create_node_survives_a_lost_connection() {
    assert_survives_lost_connections(async |proxy| {
        proxy.arm();
        let create = Entity::create().id(7).title("New");
        Entity::create_node(create, Some(2), Some(0))
            .await
            .map(drop)
    })
    .await;
}

#[tokio::test]
async fn create_tree_survives_a_lost_connection() {
    assert_survives_lost_connections(async |proxy| {
        proxy.arm();
        let below = NewNode::new(Entity::create().id(8).title("Below"));
        let top = NewNode::new(Entity::create().id(7).title("Top")).children([below]);
        Entity::create_tree(vec![top], Some(6)).await.map(drop)
    })
    .await;
}

#[tokio::test]
async fn move_to_survives_a_lost_connection() {
    assert_survives_lost_connections(async |proxy| {
        let mut node = find(2).await;
        let read = node.clone();
        proxy.arm();
        let result = node.move_to(Some(0), Some(6)).await;
        if result.is_err() {
            assert_eq!(node, read, "a failed move leaves the struct as it was");
        }
        result
    })
    .await;
}

#[tokio::test]
async fn reordering_survives_a_lost_connection() {
    assert_survives_lost_connections(async |proxy| {
        let mut node = find(5).await;
        proxy.arm();
        node.move_to(Some(0), Some(1)).await
    })
    .await;
}

#[tokio::test]
async fn add_children_survives_a_lost_connection() {
    assert_survives_lost_connections(async |proxy| {
        let parent = find(6).await;
        let mut children = vec![find(2).await, find(4).await];
        let read = children.clone();
        proxy.arm();
        let result = parent.add_children(&mut children, None).await;
        if result.is_err() {
            assert_eq!(
                children, read,
                "a failed move leaves the structs as they were"
            );
        }
        result
    })
    .await;
}

#[tokio::test]
async fn add_sibling_survives_a_lost_connection() {
    assert_survives_lost_connections(async |proxy| {
        let (mut node, mut sibling) = (find(3).await, find(4).await);
        proxy.arm();
        node.add_sibling(&mut sibling, Some(0)).await
    })
    .await;
}

#[tokio::test]
async fn delete_subtree_survives_a_lost_connection() {
    assert_survives_lost_connections(async |proxy| {
        let node = find(2).await;
        proxy.arm();
        node.delete_subtree(true).await.map(drop)
    })
    .await;
}

#[tokio::test]
async fn remove_children_survives_a_lost_connection() {
    assert_survives_lost_connections(async |proxy| {
        let node = find(1).await;
        proxy.arm();
        node.remove_children(0, Some(1)).await.map(drop)
    })
    .await;
}
