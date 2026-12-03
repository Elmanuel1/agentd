//! The live streams of one process, for a single replica and the tests.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use parking_lot::Mutex;
use shared::{BackendError, WorkspaceId};
use tokio::sync::broadcast;

use super::{KEPT, LiveEntry, LiveItem, Mark, NOTICES, NativeLiveStreams, Notice, new_epoch, whole};
use crate::types::SessionId;

/// The live streams of one process, for a single replica; nothing expires.
#[derive(Debug, Clone)]
pub struct LocalLive {
    kept: Arc<Mutex<HashMap<(WorkspaceId, SessionId), Kept>>>,
    notices: broadcast::Sender<Notice>,
}

#[derive(Debug)]
struct Kept {
    epoch: String,
    top: u64,
    entries: VecDeque<LiveEntry>,
}

impl Default for LocalLive {
    fn default() -> Self {
        Self { kept: Arc::default(), notices: broadcast::channel(NOTICES).0 }
    }
}

impl LocalLive {
    /// Forget the session's live stream, as an expired key: its next append starts another epoch.
    pub fn expire(&self, ws: &WorkspaceId, id: &SessionId) {
        self.kept.lock().remove(&(ws.clone(), id.clone()));
    }

    /// Keep only the session's latest `n` entries, as a trimmed key.
    pub fn trim(&self, ws: &WorkspaceId, id: &SessionId, n: usize) {
        if let Some(kept) = self.kept.lock().get_mut(&(ws.clone(), id.clone())) {
            let drop = kept.entries.len().saturating_sub(n);
            kept.entries.drain(..drop);
        }
    }

    /// Tell this replica's listeners they may have missed entries.
    pub fn miss(&self, id: Option<SessionId>) {
        let _ = self.notices.send(Notice::Missed(id));
    }

    /// Append `items` without pushing them, as a push this replica missed.
    pub fn append_unheard(&self, ws: &WorkspaceId, id: &SessionId, items: &[LiveItem]) {
        self.keep(ws, id, items);
    }

    fn keep(&self, ws: &WorkspaceId, id: &SessionId, items: &[LiveItem]) -> Notice {
        let mut map = self.kept.lock();
        let kept = map.entry((ws.clone(), id.clone())).or_insert_with(|| Kept {
            epoch: new_epoch(),
            top: 0,
            entries: VecDeque::new(),
        });
        let mut added = Vec::with_capacity(items.len());
        for item in items {
            kept.top += 1;
            added.push(LiveEntry { n: kept.top, item: item.clone() });
        }
        kept.entries.extend(added.iter().cloned());
        let over = kept.entries.len().saturating_sub(KEPT);
        kept.entries.drain(..over);
        Notice::Appended { session: id.clone(), epoch: kept.epoch.clone(), entries: added.into() }
    }
}

impl NativeLiveStreams for LocalLive {
    async fn append(&self, ws: &WorkspaceId, id: &SessionId, items: &[LiveItem]) -> Result<(), BackendError> {
        let notice = self.keep(ws, id, items);
        // No receiver is not an error: nothing streams here.
        let _ = self.notices.send(notice);
        Ok(())
    }

    async fn listen(&self, _ws: &WorkspaceId, _id: &SessionId) -> Result<(), BackendError> {
        Ok(())
    }

    fn unlisten(&self, _ws: &WorkspaceId, _id: &SessionId) {}

    async fn mark(&self, ws: &WorkspaceId, id: &SessionId) -> Result<Option<Mark>, BackendError> {
        let map = self.kept.lock();
        Ok(map.get(&(ws.clone(), id.clone())).map(|k| Mark { epoch: k.epoch.clone(), top: k.top }))
    }

    async fn history(
        &self,
        ws: &WorkspaceId,
        id: &SessionId,
        epoch: &str,
        after: u64,
    ) -> Result<Option<Vec<LiveEntry>>, BackendError> {
        let map = self.kept.lock();
        let Some(kept) = map.get(&(ws.clone(), id.clone())).filter(|k| k.epoch == epoch) else {
            return Ok(None);
        };
        let entries: Vec<LiveEntry> = kept.entries.iter().filter(|e| e.n > after).cloned().collect();
        Ok(whole(entries, after))
    }

    fn notices(&self) -> broadcast::Receiver<Notice> {
        self.notices.subscribe()
    }
}
