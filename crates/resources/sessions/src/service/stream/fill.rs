//! A tail's read of the log, for what the live stream no longer holds: its
//! key expired or was made again, or the gap was trimmed, or the session was
//! archived and its last events may come after the archive.

use std::time::Duration;

use super::follow::{Follow, Next};
use super::metrics::Source;
use crate::store::StoreError;

/// Events one read of the log takes.
const PAGE: usize = 1000;
/// How far before the last event sent a fill reads: each replica stamps
/// `processed_at` by its own clock, so a later event may carry an earlier time.
const MARGIN: Duration = Duration::from_secs(5);

impl Follow {
    /// Send the session's events processed since [`MARGIN`] before the last
    /// one sent (since the stream opened, when none was) that were not sent,
    /// oldest first; then stand where the live stream stood before the read.
    pub(super) async fn fill(&mut self) -> Next {
        // Read first: every entry up to it is in the log the fill reads.
        let mark = match self.live.mark(&self.ws, &self.id).await {
            Ok(mark) => mark,
            Err(e) => {
                tracing::warn!(session = %self.id, error = %e, "sessions: could not read the live stream");
                return Next::Go;
            }
        };
        let since = match self.sent_any {
            true => self.since.earlier_by(MARGIN),
            false => self.since,
        };
        let mut skip = 0;
        loop {
            let page = match self.events.processed_since(&self.ws, &self.id, since, skip, PAGE).await {
                Ok(page) => page,
                Err(StoreError::NotFound) => return self.deleted(),
                Err(e) => {
                    tracing::warn!(session = %self.id, error = %e, "sessions: could not fill a stream from the log");
                    return Next::Go;
                }
            };
            let read = page.len();
            page.into_iter().for_each(|ev| self.send(ev, None));
            if read < PAGE {
                break;
            }
            skip += read;
        }
        self.metrics.filled(Source::Postgres);
        self.at = mark;
        Next::Go
    }
}
