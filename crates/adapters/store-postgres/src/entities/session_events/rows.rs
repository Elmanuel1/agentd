//! The rows the event log's reads return.

use diesel::sql_types::{BigInt, Jsonb, Nullable};

#[derive(diesel::QueryableByName)]
pub(super) struct SeqDoc {
    #[diesel(sql_type = BigInt)]
    pub(super) seq: i64,
    #[diesel(sql_type = Jsonb)]
    pub(super) doc: serde_json::Value,
}

#[derive(diesel::QueryableByName)]
pub(super) struct CallsRow {
    #[diesel(sql_type = BigInt)]
    pub(super) cache_read: i64,
    #[diesel(sql_type = BigInt)]
    pub(super) input: i64,
    #[diesel(sql_type = BigInt)]
    pub(super) output: i64,
    #[diesel(sql_type = BigInt)]
    pub(super) unpriced: i64,
    #[diesel(sql_type = BigInt)]
    pub(super) cost: i64,
}

#[derive(diesel::QueryableByName)]
pub(super) struct MaybeDoc {
    #[diesel(sql_type = Nullable<Jsonb>)]
    pub(super) doc: Option<serde_json::Value>,
}
