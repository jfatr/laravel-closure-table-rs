# Conventions for laravel-closure-table

This crate is a package for [laravel-rust](https://docs.rs/laravel-rust), a port of
`franzose/closure-table`. It follows the conventions of Spatie's laravel-rust packages
(`spatie-laravel-query-builder`, `spatie-laravel-permission`) and of the framework itself. Review
every change against these rules.

## Rust API

1. Follow the [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/).
2. Every public type implements `Debug` (the `missing_debug_implementations` lint enforces it).
3. Every public item has documentation (`missing_docs`). A public function that returns `Result` documents its
   failures in an `# Errors` section (`clippy::missing_errors_doc`, part of `clippy::pedantic`).
4. Expected failures return typed errors, never panic: a refused tree change is a `laravel_closure_table::Error`
   with an HTTP status, and a database failure is the framework's `laravel::Error`.
5. No `unsafe` (`unsafe_code = "forbid"`).
6. Futures returned by `ClosureTable` methods are `Send`, so they can run in handlers and jobs.

## laravel-rust

7. Depend on `laravel-rust` with a caret requirement (`version = "0.5"`), never an exact pin (`=0.5.x`).
8. Use the framework's public facade (`laravel::…`). A `#[doc(hidden)]` item is allowed only when no public API
   does the same thing generically, and only in `src/access.rs`, which says why.
9. Reuse what the framework owns: model queries, `Connection::transaction`, `insert_using`, schema blueprints,
   `laravel::errors::Status`.
10. Database work goes through the query builder with bound values, never SQL built from values. Column and
    table names come from the model's constants.
11. Every write runs in one transaction on the model's connection and leaves the tree consistent: the closure
    table holds exactly the paths `parent_id` implies, and siblings sit at positions `0..n`. The
    framework repeats a query that loses its connection outside a transaction, so no query of a write may run
    outside the write's own.
12. Keep SQL portable across SQLite, PostgreSQL and MySQL (for example, MySQL refuses a `delete` whose subquery
    reads the same table without a derived table).

## Behaviour

13. Behaviour follows `franzose/closure-table` v6 unless the README's comparison table says otherwise. A new
    difference adds a row to that table.

## Tests and docs

14. A bug fix comes with a regression test. Integration tests run a real laravel-rust application on in-memory
    SQLite (`tests/common`); the same tests run on PostgreSQL or MySQL when `POSTGRES_URL` or `MYSQL_URL` is
    set (`common::app`, with the driver's feature and `--test-threads=1`). A test that needs a second database,
    such as a read replica (`tests/replicas.rs`), runs on two SQLite files whatever the environment, and says so
    in its module docs. A test that loses the connection (`tests/lost_connections.rs`) needs one of the
    servers, and prints `SKIPPED` on SQLite; a new write gets a test there. Every write test ends with
    `assert_consistent()`. A test of a write that goes around the crate (a raw delete) ends with
    `assert_paths_consistent()` and asserts the positions it leaves.
15. A change to the public API updates the README example and the comparison table.
16. `Cargo.lock` stays committed, so CI and advisory checks are reproducible.
17. `scripts/check` must pass: formatting, clippy with `-D warnings`, tests, doctests and docs with `-D warnings`.
