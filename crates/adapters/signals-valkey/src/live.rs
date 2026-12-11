//! [`LiveStreams`](sessions::live::LiveStreams) over Valkey. Per session, one
//! hash tag: the stream `agentd:live:{<ws>:<session>}` of numbered entries,
//! its hash `...:meta` (`epoch`, `top`), the sorted set `...:known` of the
//! items stored, by number, all expiring [`TTL`] after the last append, and
//! the channel of the stream's name, which each append's entries are pushed
//! on (`SPUBLISH` on a cluster).

use std::time::Duration;

use redis::{ErrorKind, RedisError};
use serde::{Deserialize, Serialize};
use sessions::live::{KEPT, LiveEntry, LiveItem, Mark, NOTICES, NativeLiveStreams, Notice, new_epoch, whole};
use sessions::types::SessionId;
use shared::{BackendError, WorkspaceId};
use tokio::sync::broadcast;

use crate::valkey::{self, Heard, Listener, Shared};

const PREFIX: &str = "agentd:live:";
/// How long a live stream is kept after its last append.
const TTL: Duration = Duration::from_secs(300);
/// The longest a stream waits to subscribe, or to read where its live stream stands.
const WAIT: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub struct ValkeyLive {
    shared: valkey::Shared,
    listener: Listener,
    notices: broadcast::Sender<Notice>,
}

const APPEND: &str = include_str!("live/append.lua");
const HISTORY: &str = include_str!("live/history.lua");

impl std::fmt::Debug for ValkeyLive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ValkeyLive").finish_non_exhaustive()
    }
}

/// What an append pushes on its session's channel.
#[derive(Serialize, Deserialize)]
struct Pushed {
    epoch: String,
    entries: Vec<LiveEntry>,
}

impl ValkeyLive {
    /// Live streams on `valkey`, and this replica's subscriber. Both connect
    /// when first used, so a replica starts while Valkey is down.
    pub fn connect(valkey: &valkey::Valkey) -> Result<Self, RedisError> {
        let notices = broadcast::channel(NOTICES).0;
        let heard = notices.clone();
        let listener = Listener::start(
            valkey,
            Box::new(move |h| {
                if let Some(notice) = notice(h) {
                    let _ = heard.send(notice);
                }
            }),
        );
        Ok(Self { shared: valkey.shared()?, listener, notices })
    }
}

impl NativeLiveStreams for ValkeyLive {
    #[tracing::instrument(skip_all, name = "signals.valkey.live::append", err(Debug, level = "debug"))]
    async fn append(&self, ws: &WorkspaceId, id: &SessionId, items: &[LiveItem]) -> Result<(), BackendError> {
        let key = channel(ws, id);
        let mut call = redis::cmd("EVAL");
        call.arg(APPEND).arg(3).arg(&key).arg(format!("{key}:meta")).arg(format!("{key}:known"));
        call.arg(new_epoch()).arg(TTL.as_millis() as u64).arg(KEPT);
        for item in items {
            // What the append knows the item by: a session has one archived end and one deleted end.
            let known_as = match item {
                LiveItem::Event { event, .. } => event.id.as_str(),
                LiveItem::Archived => "archived",
                LiveItem::Deleted => "deleted",
            };
            call.arg(known_as).arg(serde_json::to_string(item).map_err(BackendError::new)?);
        }
        let mut conn = self.shared.get().await.map_err(BackendError::new)?;
        let (epoch, numbers): (String, Vec<u64>) =
            call.query_async(&mut conn).await.map_err(BackendError::new)?;
        // An item stored before is pushed again: its first push may be the one that failed.
        let mut entries: Vec<LiveEntry> =
            items.iter().zip(numbers).map(|(item, n)| LiveEntry { n, item: item.clone() }).collect();
        entries.sort_by_key(|e| e.n);
        let numbers: Vec<u64> = entries.iter().map(|e| e.n).collect();
        let pushed =
            serde_json::to_string(&Pushed { epoch: epoch.clone(), entries }).map_err(BackendError::new)?;
        // A cluster's sharded channel lives on the keys' slot, so the push stays on their node.
        let publish = match self.shared {
            Shared::Single(..) => "PUBLISH",
            Shared::Cluster(..) => "SPUBLISH",
        };
        let receivers: u64 = redis::cmd(publish)
            .arg(&key)
            .arg(pushed)
            .query_async(&mut conn)
            .await
            .map_err(BackendError::new)?;
        tracing::debug!(session = %id, %epoch, ?numbers, receivers, "live: appended and pushed");
        Ok(())
    }

    #[tracing::instrument(skip_all, name = "signals.valkey.live::listen", err(Debug, level = "debug"))]
    async fn listen(&self, ws: &WorkspaceId, id: &SessionId) -> Result<(), BackendError> {
        let channel = channel(ws, id);
        tokio::time::timeout(WAIT, self.listener.listen(&channel))
            .await
            .map_err(BackendError::new)?
            .map_err(BackendError::new)
    }

    fn unlisten(&self, ws: &WorkspaceId, id: &SessionId) {
        self.listener.unlisten(&channel(ws, id));
    }

    #[tracing::instrument(skip_all, name = "signals.valkey.live::mark", err(Debug, level = "debug"))]
    async fn mark(&self, ws: &WorkspaceId, id: &SessionId) -> Result<Option<Mark>, BackendError> {
        let meta = format!("{}:meta", channel(ws, id));
        let read = tokio::time::timeout(WAIT, async {
            let mut conn = self.shared.get().await?;
            let cmd = redis::cmd("HMGET").arg(meta).arg("epoch").arg("top").clone();
            cmd.query_async::<(Option<String>, Option<u64>)>(&mut conn).await
        });
        let (epoch, top) = read.await.map_err(BackendError::new)?.map_err(BackendError::new)?;
        Ok(epoch.zip(top).map(|(epoch, top)| Mark { epoch, top }))
    }

    #[tracing::instrument(skip_all, name = "signals.valkey.live::history", err(Debug, level = "debug"))]
    async fn history(
        &self,
        ws: &WorkspaceId,
        id: &SessionId,
        epoch: &str,
        after: u64,
    ) -> Result<Option<Vec<LiveEntry>>, BackendError> {
        let key = channel(ws, id);
        let mut call = redis::cmd("EVAL");
        call.arg(HISTORY).arg(2).arg(&key).arg(format!("{key}:meta")).arg(epoch).arg(after + 1);
        let mut conn = self.shared.get().await.map_err(BackendError::new)?;
        let Some(flat) =
            call.query_async::<Option<Vec<String>>>(&mut conn).await.map_err(BackendError::new)?
        else {
            return Ok(None);
        };
        let entries = flat
            .chunks(2)
            .map(|pair| match pair {
                [id, item] => Some(LiveEntry { n: number(id)?, item: serde_json::from_str(item).ok()? }),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| {
                BackendError::new(RedisError::from((
                    ErrorKind::UnexpectedReturnType,
                    "a live stream entry does not decode",
                )))
            })?;
        Ok(whole(entries, after))
    }

    fn notices(&self) -> broadcast::Receiver<Notice> {
        self.notices.subscribe()
    }
}

/// The session's stream key, which is also its channel.
fn channel(ws: &WorkspaceId, id: &SessionId) -> String {
    format!("{PREFIX}{{{}:{id}}}", ws.as_str())
}

fn session_of(channel: &str) -> Option<SessionId> {
    let tag = channel.strip_prefix(PREFIX)?.strip_prefix('{')?.strip_suffix('}')?;
    SessionId::parse(tag.rsplit_once(':')?.1).ok()
}

/// An entry id's number: entries are `0-<n>`.
fn number(id: &str) -> Option<u64> {
    id.strip_prefix("0-")?.parse().ok()
}

fn notice(heard: Heard) -> Option<Notice> {
    match heard {
        Heard::Message { channel, payload } => {
            let session = session_of(&channel)?;
            match serde_json::from_str::<Pushed>(&payload) {
                Ok(pushed) => {
                    Some(Notice::Appended { session, epoch: pushed.epoch, entries: pushed.entries.into() })
                }
                // The error's text may quote event content: log where it failed, not what.
                // The tail reads the entries from the history instead.
                Err(e) => {
                    let (category, line, column) = (e.classify(), e.line(), e.column());
                    tracing::warn!(?category, line, column, "live: a pushed entry does not decode");
                    Some(Notice::Missed(Some(session)))
                }
            }
        }
        Heard::Missed(None) => Some(Notice::Missed(None)),
        Heard::Missed(Some(channel)) => Some(Notice::Missed(Some(session_of(&channel)?))),
    }
}

#[cfg(test)]
#[path = "live/tests.rs"]
mod tests;
