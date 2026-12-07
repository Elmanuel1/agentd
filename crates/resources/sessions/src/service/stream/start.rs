//! A tail's start, apart from the request that lists it: a request that stops
//! waiting leaves no listen behind, and every request joining the tail learns
//! how the start went.

use shared::BackendError;
use tokio::sync::{mpsc, watch};

use super::follow::{Follow, Next};
use crate::live::Notice;

/// `None` while the tail starts; then whether it follows its live stream.
pub(super) type Started = Option<Result<(), BackendError>>;

/// Listen, read where the live stream stands, then follow it. The stream
/// has no replay: it starts after the latest live entry, heard from before
/// that entry is read so none falls between.
pub(super) async fn start(mut follow: Follow, inbox: mpsc::Receiver<Notice>, ready: watch::Sender<Started>) {
    let (ws, id, live) = (follow.ws.clone(), follow.id.clone(), follow.live.clone());
    let mark = match live.listen(&ws, &id).await {
        Ok(()) => live.mark(&ws, &id).await.inspect_err(|_| live.unlisten(&ws, &id)),
        Err(e) => Err(e),
    };
    // An end committed after the stream's session read lies before the mark:
    // the session read after the mark finds it.
    let started = match mark {
        Ok(mark) => follow.ended().await.map(|end| (mark, end)).map_err(|e| {
            live.unlisten(&ws, &id);
            BackendError::new(e)
        }),
        Err(e) => Err(e),
    };
    match started {
        Ok((mark, end)) => {
            tracing::debug!(session = %id, ?mark, ended = end.is_some(), "sessions: a tail started");
            ready.send_replace(Some(Ok(())));
            follow.run(inbox, mark, end.unwrap_or(Next::Go)).await;
        }
        Err(e) => {
            // The next stream lists a tail of its own.
            follow.unlist();
            ready.send_replace(Some(Err(e)));
        }
    }
}
