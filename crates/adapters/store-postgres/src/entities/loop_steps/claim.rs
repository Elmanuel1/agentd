//! Claiming a due step under a lease, within its workspace's limit.

use ::sessions::steps::Claim;
use ::sessions::store::StoreError;
use ::sessions::types::{SessionId, ThreadId};
use diesel::OptionalExtension;
use diesel::sql_types::{BigInt, Text};
use diesel_async::{AsyncConnection, RunQueryDsl};
use shared::WorkspaceId;

use super::KEY;
use super::rows::{Claimed, Counts, Due, Flag};
use crate::{PgBackend, diesel_be, pool_be};

/// The oldest due step, held by `owner`; see `Steps::claim`.
#[tracing::instrument(
    skip_all,
    name = "store.postgres.entities::loop_steps::claim::claim",
    err(Debug, level = "debug")
)]
pub(super) async fn claim(
    backend: &PgBackend,
    owner: &str,
    lease: i64,
    per_workspace: i64,
) -> Result<Option<Claim>, StoreError> {
    let mut conn = backend.diesel.write().await.map_err(pool_be)?;
    conn.transaction::<_, diesel::result::Error, _>(async move |c| {
                let due: Option<Due> = diesel::sql_query(
                    "SELECT workspace_id, session_id, thread_id FROM loop_steps
                     WHERE due_at <= now() AND (lease_until IS NULL OR lease_until < now())
                     ORDER BY due_at LIMIT 1 FOR UPDATE SKIP LOCKED",
                )
                .get_result(c)
                .await
                .optional()?;
                let Some(due) = due else { return Ok(None) };
                // A claimer never waits on the workspace lock while it holds a row.
                let free: Flag = diesel::sql_query("SELECT pg_try_advisory_xact_lock(hashtext($1)) AS held")
                    .bind::<Text, _>(&due.workspace_id)
                    .get_result(c)
                    .await?;
                if !free.held {
                    return Ok(None);
                }
                let busy: Counts = diesel::sql_query(
                    "SELECT count(*) AS leased, 0::bigint AS due FROM loop_steps WHERE workspace_id = $1 AND lease_until > now()",
                )
                .bind::<Text, _>(&due.workspace_id)
                .get_result(c)
                .await?;
                if busy.leased >= per_workspace {
                    // Rows another transaction holds are skipped, never waited on.
                    diesel::sql_query(
                        "WITH free AS (SELECT workspace_id, session_id, thread_id FROM loop_steps \
                         WHERE workspace_id = $1 AND (lease_until IS NULL OR lease_until < now()) FOR UPDATE SKIP LOCKED) \
                         UPDATE loop_steps l SET due_at = greatest(l.due_at, now() + interval '1 second') FROM free \
                         WHERE l.workspace_id = free.workspace_id AND l.session_id = free.session_id \
                         AND l.thread_id = free.thread_id",
                    )
                    .bind::<Text, _>(&due.workspace_id)
                    .execute(c)
                    .await?;
                    return Ok(None);
                }
                let held: Claimed = diesel::sql_query(format!(
                    "UPDATE loop_steps SET lease_owner = $3, lease_until = now() + make_interval(secs => $4),
                     attempts = attempts + 1 WHERE {KEY} AND thread_id = $5
                     RETURNING attempts, wakes, greatest(0, extract(epoch FROM now() - due_at) * 1000)::bigint AS waited_ms"
                ))
                .bind::<Text, _>(&due.workspace_id)
                .bind::<Text, _>(&due.session_id)
                .bind::<Text, _>(owner)
                .bind::<BigInt, _>(lease)
                .bind::<Text, _>(&due.thread_id)
                .get_result(c)
                .await?;
                let session = SessionId::parse(&due.session_id).map_err(|e| diesel::result::Error::DeserializationError(e.into()))?;
                let thread = match due.thread_id.as_str() {
                    "" => None,
                    t => Some(ThreadId::parse(t).map_err(|e| diesel::result::Error::DeserializationError(e.into()))?),
                };
                Ok(Some(Claim {
                    workspace: WorkspaceId::new(due.workspace_id),
                    session,
                    thread,
                    owner: owner.to_owned(),
                    attempts: held.attempts,
                    wakes: held.wakes,
                    waited_ms: held.waited_ms,
                }))
            })
        .await
        .map_err(diesel_be)
}
