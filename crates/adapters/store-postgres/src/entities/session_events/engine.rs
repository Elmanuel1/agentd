//! The loop's reads of the event log, each event with the `engine` object
//! stored beside it.

use ::sessions::store::{Calls, EngineEvents, NativeEngineReads, StoreError, ThreadRead};
use ::sessions::types::{SessionId, ThreadId};
use diesel::sql_types::{Bool, Nullable, Text};
use diesel_async::RunQueryDsl;
use shared::WorkspaceId;

use super::PgSessionEventLog;
use super::rows::{CallsRow, SeqDoc};
use crate::{diesel_be, parse_doc, pool_be};

/// Each thread's events from where its latest checkpoint's prompt starts (the
/// snapshot it resumes from; its covered event for a checkpoint that kept no
/// `from_seq`), or from its first with `$4`, only thread `$3`'s
/// when it is set, with every session event, the outcomes' spans, the
/// client events that answer no call and the answers to its calls, which
/// need not carry its thread. The cuts read V11's index; the rest V27's.
/// With `$3` unset (the session's step, which builds no prompt), a processed
/// successful tool result comes with no content.
const STEP: &str = "WITH cuts AS (
       SELECT DISTINCT ON (1) coalesce(doc->>'session_thread_id', '') AS thread_id,
              coalesce((doc->'checkpoint'->>'from_seq')::bigint, (doc->'checkpoint'->>'through_seq')::bigint)
                AS through
       FROM session_events
       WHERE workspace_id = $1 AND session_id = $2 AND doc->>'type' = 'agent.thread_context_compacted'
       ORDER BY 1, (doc->'checkpoint'->>'through_seq')::bigint DESC NULLS LAST)
     SELECT e.seq, CASE
         WHEN $3::text IS NULL
           AND e.event_type IN ('agent.tool_result', 'agent.mcp_tool_result', 'user.tool_result',
                                'user.custom_tool_result')
           AND e.doc->>'processed_at' IS NOT NULL
           AND NOT coalesce((e.doc->>'is_error')::boolean, false)
         THEN jsonb_set(e.doc, '{content}', '[]'::jsonb) ELSE e.doc END AS doc
     FROM session_events e
     LEFT JOIN cuts c ON c.thread_id = e.thread_id
     LEFT JOIN session_events m ON e.event_type IN ('user.tool_result', 'user.custom_tool_result')
       AND m.workspace_id = $1 AND m.session_id = $2 AND m.thread_id = $3
       AND m.event_id = coalesce(e.doc->>'tool_use_id', e.doc->>'custom_tool_use_id')
     WHERE e.workspace_id = $1 AND e.session_id = $2 AND (
       (($3::text IS NULL OR e.thread_id = $3) AND ($4 OR e.seq >= coalesce(c.through, 0)))
       OR e.event_type LIKE 'session.%'
       OR e.event_type LIKE 'span.outcome_evaluation%'
       OR e.event_type IN ('user.message', 'user.interrupt', 'user.tool_confirmation',
                           'user.define_outcome', 'system.message')
       OR m.event_id IS NOT NULL)
     ORDER BY e.seq";

/// The session's model calls added up; a cost is kept at `$3`.
const CALLS: &str = "SELECT
       coalesce(sum((doc->'model_usage'->>'cache_read_input_tokens')::bigint) FILTER (WHERE {OK}), 0)::bigint
         AS cache_read,
       coalesce(sum((doc->'model_usage'->>'input_tokens')::bigint
                    + coalesce((doc->'model_usage'->>'cache_creation_input_tokens')::bigint, 0))
         FILTER (WHERE {OK}), 0)::bigint AS input,
       coalesce(sum((doc->'model_usage'->>'output_tokens')::bigint) FILTER (WHERE {OK}), 0)::bigint AS output,
       count(*) FILTER (WHERE {OK} AND NOT coalesce(doc->'engine' ? $3, false)) AS unpriced,
       coalesce(sum((doc->'engine'->>$3)::bigint), 0)::bigint AS cost
     FROM session_events
     WHERE workspace_id = $1 AND session_id = $2 AND event_type = 'span.model_request_end'";

/// A model call that did not fail.
const OK: &str = "NOT coalesce((doc->>'is_error')::boolean, false)";

/// Each event with its kept object, which names the event's `seq`, as a
/// checkpoint records it.
fn engine(rows: Vec<SeqDoc>) -> Result<EngineEvents, StoreError> {
    rows.into_iter()
        .map(|SeqDoc { seq, doc }| {
            let mut kept = doc.get("engine").cloned().unwrap_or_else(|| serde_json::json!({}));
            if let Some(k) = kept.as_object_mut() {
                k.insert("seq".into(), serde_json::json!(seq));
            }
            Ok((parse_doc(doc)?, Some(kept)))
        })
        .collect()
}

/// A step's read: of every thread (`None`) or one, as `how` says.
struct Step<'a> {
    thread: Option<&'a str>,
    how: Option<ThreadRead>,
}

impl PgSessionEventLog {
    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::session_events::engine::step",
        err(Debug, level = "debug")
    )]
    async fn step(
        &self,
        ws: &WorkspaceId,
        id: &SessionId,
        read: Step<'_>,
    ) -> Result<EngineEvents, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let rows: Vec<SeqDoc> = diesel::sql_query(STEP)
            .bind::<Text, _>(ws.as_str())
            .bind::<Text, _>(id.as_str())
            .bind::<Nullable<Text>, _>(read.thread)
            .bind::<Bool, _>(read.how.is_some_and(|h| h.whole))
            .load(&mut conn)
            .await
            .map_err(diesel_be)?;
        engine(rows)
    }
}

impl NativeEngineReads for PgSessionEventLog {
    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::session_events::engine::engine_events",
        err(Debug, level = "debug")
    )]
    async fn engine_events(&self, ws: &WorkspaceId, id: &SessionId) -> Result<EngineEvents, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let rows: Vec<SeqDoc> = diesel::sql_query(
            "SELECT seq, doc FROM session_events WHERE workspace_id = $1 AND session_id = $2 ORDER BY seq",
        )
        .bind::<Text, _>(ws.as_str())
        .bind::<Text, _>(id.as_str())
        .load(&mut conn)
        .await
        .map_err(diesel_be)?;
        engine(rows)
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::session_events::engine::step_events",
        err(Debug, level = "debug")
    )]
    async fn step_events(&self, ws: &WorkspaceId, id: &SessionId) -> Result<EngineEvents, StoreError> {
        self.step(ws, id, Step { thread: None, how: None }).await
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::session_events::engine::thread_events",
        err(Debug, level = "debug")
    )]
    async fn thread_events(
        &self,
        ws: &WorkspaceId,
        id: &SessionId,
        thread: Option<&ThreadId>,
        how: ThreadRead,
    ) -> Result<EngineEvents, StoreError> {
        self.step(ws, id, Step { thread: Some(thread.map_or("", ThreadId::as_str)), how: Some(how) }).await
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::session_events::engine::calls",
        err(Debug, level = "debug")
    )]
    async fn calls(&self, ws: &WorkspaceId, id: &SessionId, cost: &str) -> Result<Calls, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let row: CallsRow = diesel::sql_query(CALLS.replace("{OK}", OK))
            .bind::<Text, _>(ws.as_str())
            .bind::<Text, _>(id.as_str())
            .bind::<Text, _>(cost)
            .get_result(&mut conn)
            .await
            .map_err(diesel_be)?;
        let n = |v: i64| u64::try_from(v).unwrap_or_default();
        Ok(Calls {
            cache_read_input_tokens: n(row.cache_read),
            input_tokens: n(row.input),
            output_tokens: n(row.output),
            unpriced: n(row.unpriced),
            cost: n(row.cost),
        })
    }
}
