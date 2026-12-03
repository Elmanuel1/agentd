//! The rows the event log's reads return.

use diesel::sql_types::{BigInt, Jsonb};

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
