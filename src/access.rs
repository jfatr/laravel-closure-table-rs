//! The only place this crate touches `#[doc(hidden)]` framework items (AGENTS.md, rule 8).
//!
//! laravel-rust has no public API that, for any `M: Model`, starts a query of `M` or reads a
//! column's value from a model: `#[model]` generates `M::query()` and the fields as inherent items,
//! which generic code can't name. `__query` and `Column::get` are what the framework's own generic
//! code (relations, route binding) uses for that, so they are wrapped here and nowhere else.

use laravel::db::Builder;
use laravel::model::{Column, Model};

/// A new query of `M` on the model's connection, as `M::query()` returns it.
pub(crate) fn query<M: Model>() -> Builder<M> {
    laravel::model::__query::<M>()
}

/// The model's value for `column`.
pub(crate) fn get<M, T>(column: Column<M, T>, model: &M) -> &T {
    column.get(model)
}
