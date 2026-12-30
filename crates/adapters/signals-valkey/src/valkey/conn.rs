//! The connections commands run on: a blocking reader's own, and the one short commands share.

use std::sync::Arc;

use redis::aio::{ConnectionLike, ConnectionManager, MultiplexedConnection};
use redis::cluster_async::ClusterConnection;
use redis::{Cmd, Pipeline, RedisFuture, RedisResult, Value};

use super::Cluster;

/// A connection the commands run on.
pub(crate) enum Conn {
    Single(MultiplexedConnection),
    Cluster(ClusterConnection),
}

/// The connection short commands share.
#[derive(Clone)]
pub(crate) enum Shared {
    Single(ConnectionManager),
    Cluster(Arc<Cluster>),
}

impl Shared {
    /// The connection, made in the background from the first use on.
    #[tracing::instrument(skip_all, name = "signals.valkey.valkey::conn::get")]
    pub(crate) async fn get(&self) -> RedisResult<SharedConn> {
        match self {
            Self::Single(manager) => Ok(SharedConn::Single(manager.clone())),
            Self::Cluster(cluster) => cluster.shared().await.map(SharedConn::Cluster),
        }
    }

    /// Connect now rather than on the first command; while Valkey is down, that command connects.
    #[tracing::instrument(skip_all, name = "signals.valkey.valkey::conn::open")]
    pub(super) async fn open(self) {
        let pinged = async { redis::cmd("PING").query_async::<()>(&mut self.get().await?).await };
        if let Err(e) = pinged.await {
            tracing::debug!(error = %e, "valkey: the shared connection opens on its first command");
        }
    }
}

/// A clone of the shared connection.
pub(crate) enum SharedConn {
    Single(ConnectionManager),
    Cluster(ClusterConnection),
}

macro_rules! delegate {
    ($ty:ident, $a:ident, $b:ident) => {
        impl ConnectionLike for $ty {
            fn req_packed_command<'a>(&'a mut self, cmd: &'a Cmd) -> RedisFuture<'a, Value> {
                match self {
                    Self::$a(c) => c.req_packed_command(cmd),
                    Self::$b(c) => c.req_packed_command(cmd),
                }
            }

            fn req_packed_commands<'a>(
                &'a mut self,
                pipeline: &'a Pipeline,
                offset: usize,
                count: usize,
            ) -> RedisFuture<'a, Vec<Value>> {
                match self {
                    Self::$a(c) => c.req_packed_commands(pipeline, offset, count),
                    Self::$b(c) => c.req_packed_commands(pipeline, offset, count),
                }
            }

            fn get_db(&self) -> i64 {
                match self {
                    Self::$a(c) => c.get_db(),
                    Self::$b(c) => c.get_db(),
                }
            }
        }
    };
}

delegate!(Conn, Single, Cluster);
delegate!(SharedConn, Single, Cluster);
