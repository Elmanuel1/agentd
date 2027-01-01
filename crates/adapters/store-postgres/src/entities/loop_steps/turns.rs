//! The turns a commit ends, read from the log before the commit's own events land.

use ::sessions::events::{Event, EventPayload, SessionEvent};
use ::sessions::steps::Claim;
use ::sessions::types::{ThreadId, primary_thread_id};
use diesel::sql_types::{Array, Text};
use diesel_async::{AsyncPgConnection, RunQueryDsl};

#[derive(diesel::QueryableByName)]
struct Thread {
    #[diesel(sql_type = Text)]
    thread_id: String,
}

/// Of the threads `events` idle, those at work until now. The log opens every
/// thread but the primary and a grader's, which tells a grader's apart.
pub(super) async fn ended(
    c: &mut AsyncPgConnection,
    claim: &Claim,
    events: &[Event],
) -> Result<Vec<ThreadId>, diesel::result::Error> {
    let idled: Vec<&ThreadId> = events
        .iter()
        .filter(|e| matches!(e.payload, EventPayload::Session(SessionEvent::ThreadStatusIdle { .. })))
        .filter_map(|e| e.session_thread_id.as_ref())
        .collect();
    if idled.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<&str> = idled.iter().map(|t| t.as_str()).collect();
    let rows: Vec<Thread> = diesel::sql_query(
        "SELECT thread_id FROM session_events \
         WHERE workspace_id = $1 AND session_id = $2 AND thread_id = ANY($3) AND event_type IN \
         ('session.thread_created', 'session.thread_status_running', 'session.thread_status_idle') \
         GROUP BY thread_id \
         HAVING max(seq) FILTER (WHERE event_type = 'session.thread_status_running') \
                > coalesce(max(seq) FILTER (WHERE event_type = 'session.thread_status_idle'), 0) \
            AND (thread_id = $4 OR bool_or(event_type = 'session.thread_created'))",
    )
    .bind::<Text, _>(claim.workspace.as_str())
    .bind::<Text, _>(claim.session.as_str())
    .bind::<Array<Text>, _>(&ids)
    .bind::<Text, _>(primary_thread_id(&claim.session).as_str())
    .load(c)
    .await?;
    Ok(idled.into_iter().filter(|t| rows.iter().any(|r| r.thread_id == t.as_str())).cloned().collect())
}
