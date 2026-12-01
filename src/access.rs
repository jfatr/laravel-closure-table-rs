//! The only place this crate touches `#[doc(hidden)]` framework items (AGENTS.md, rule 8).
//!
//! laravel-rust has no public API that, for any `M: Model`, starts a query of `M` or reads a
//! column's value from a model: `#[model]` generates `M::query()` and the fields as inherent items,
//! which generic code can't name. `__query` and `Column::get` are what the framework's own generic
//! code (relations, route binding) uses for that, so they are wrapped here and nowhere else.
//!
//! Nor does it have one that sets a column on any model's create builder: `#[model]` generates a
//! setter per field, and generic code reaches the columns only through `CreateBuilder::set`, which
//! the generated builders convert to and from.

use laravel::db::Builder;
use laravel::model::{Column, CreateBuilder, Model};

/// A new query of `M` on the model's connection, as `M::query()` returns it.
pub(crate) fn query<M: Model>() -> Builder<M> {
    laravel::model::__query::<M>()
}

/// The model's value for `column`.
pub(crate) fn get<M, T>(column: Column<M, T>, model: &M) -> &T {
    column.get(model)
}

/// `create` with `column` set to `value`, replacing any value the caller gave it.
pub(crate) fn set<M, T>(create: M::Create, column: Column<M, T>, value: T) -> M::Create
where
    M: Model,
    T: laravel::db::IntoExpr + Clone + Send + Sync + 'static,
{
    let builder: CreateBuilder<M> = create.into();
    builder.set(column, value).into()
}
