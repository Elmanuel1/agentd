//! The change feed: committed row changes and logical messages read from the
//! database's log (Debezium over the Postgres WAL), handed to the handler of
//! each source. Delivery is at least once, so every handler is idempotent.

use crate::ports::BoxFuture;
use serde_json::Value;
use std::future::Future;

use crate::{BackendError, Timestamp};

mod debezium;
mod delivery;
pub use delivery::deliver;

/// What a change did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeOp {
    /// Inserted (`c`), or read by the initial snapshot (`r`).
    Insert,
    /// Updated (`u`).
    Update,
    /// Deleted (`d`).
    Delete,
    /// A logical message (`m`): its prefix is the change's `table`, its
    /// content the change's `after`.
    Message,
}

/// Where a change sits in the database's log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// Its log sequence number (`source.lsn`).
    pub lsn: u64,
    /// Its transaction (`source.txId`); none for a message outside one.
    pub tx_id: Option<i64>,
    /// When its transaction committed (`source.ts_ms`).
    pub committed_at: Timestamp,
}

/// One committed change.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// The table, unqualified, or a message's prefix.
    pub table: String,
    /// What happened.
    pub op: ChangeOp,
    /// Where it sits in the log, when the event says.
    pub position: Option<Position>,
    /// The row before, for an update or delete.
    pub before: Option<Value>,
    /// The row after, for an insert or update; a message's content, as JSON
    /// when it parses, else as a string.
    pub after: Option<Value>,
}

/// What a handler reads from the feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The changes of one table, unqualified.
    Table(String),
    /// The logical messages.
    Messages,
}

impl Source {
    /// Its Kafka topic or Valkey stream among those of Debezium's `prefix`.
    pub fn topic(&self, prefix: &str) -> String {
        match self {
            Self::Table(table) => format!("{prefix}.public.{table}"),
            Self::Messages => format!("{prefix}.message"),
        }
    }
}

/// Reacts to the changes of one source.
pub trait ChangeHandler: Send + Sync {
    /// What it reads.
    fn source(&self) -> Source;
    /// Whether its changes must be handled one at a time, in commit order.
    fn ordered(&self) -> bool;
    /// Whether the changes of one Debezium key (a row's key columns) must be
    /// handled in commit order; changes of other keys may be handled apart.
    fn keyed(&self) -> bool;
    /// Handle `change`; an error leaves it to be handled again.
    fn handle<'a>(&'a self, change: &'a Change) -> BoxFuture<'a, Result<(), BackendError>>;
}

/// What an adapter implements to provide [`ChangeHandler`]; the methods are documented there.
pub trait NativeChangeHandler: Send + Sync {
    fn source(&self) -> Source;
    fn ordered(&self) -> bool {
        false
    }
    fn keyed(&self) -> bool {
        false
    }
    fn handle(&self, change: &Change) -> impl Future<Output = Result<(), BackendError>> + Send;
}

impl<T: NativeChangeHandler> ChangeHandler for T {
    fn source(&self) -> Source {
        NativeChangeHandler::source(self)
    }
    fn ordered(&self) -> bool {
        NativeChangeHandler::ordered(self)
    }
    fn keyed(&self) -> bool {
        NativeChangeHandler::keyed(self)
    }
    fn handle<'a>(&'a self, change: &'a Change) -> BoxFuture<'a, Result<(), BackendError>> {
        Box::pin(NativeChangeHandler::handle(self, change))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_names_its_topic() {
        assert_eq!(Source::Table("vaults".into()).topic("agentd"), "agentd.public.vaults");
        assert_eq!(Source::Messages.topic("agentd"), "agentd.message");
    }
}
