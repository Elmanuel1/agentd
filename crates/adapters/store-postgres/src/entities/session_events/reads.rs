//! The session event log's reads.

use ::sessions::events::Event;
use ::sessions::store::{EventFilter, NativeEngineReads, NativeSessionEventReads, Order, StoreError};
use ::sessions::types::SessionId;
use diesel::sql_types::{Array, BigInt, Nullable, Text, Timestamptz};
use diesel::{ExpressionMethods, OptionalExtension, QueryDsl};
use diesel_async::RunQueryDsl;
use shared::{Pagination, Timestamp, WorkspaceId};

use super::PgSessionEventLog;
use super::rows::MaybeDoc;
use crate::schema::sessions;
use crate::{DocRow, diesel_be, parse_doc, pool_be};

/// Committed by every transaction older than the oldest one still running:
/// an event below it can no longer be overtaken by one that commits late.
const SETTLED: &str = "xid < pg_snapshot_xmin(pg_current_snapshot())";

/// A client event the agent has not taken yet.
const QUEUED: &str =
    "doc->>'processed_at' IS NULL AND (doc->>'type' LIKE 'user.%' OR doc->>'type' = 'system.message')";

impl PgSessionEventLog {
    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::session_events::reads::require_session",
        err(Debug, level = "debug")
    )]
    async fn require_session(&self, ws: &WorkspaceId, id: &SessionId) -> Result<(), StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let exists: Option<String> = sessions::table
            .filter(sessions::workspace_id.eq(ws.as_str()))
            .filter(sessions::session_id.eq(id.as_str()))
            .select(sessions::session_id)
            .first(&mut conn)
            .await
            .optional()
            .map_err(diesel_be)?;
        exists.map(|_| ()).ok_or(StoreError::NotFound)
    }
}

impl NativeSessionEventReads for PgSessionEventLog {
    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::session_events::reads::events",
        err(Debug, level = "debug")
    )]
    async fn events(&self, ws: &WorkspaceId, id: &SessionId) -> Result<Vec<Event>, StoreError> {
        self.require_session(ws, id).await?;
        Ok(NativeEngineReads::engine_events(self, ws, id).await?.into_iter().map(|(e, _)| e).collect())
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::session_events::reads::unprocessed_events",
        err(Debug, level = "debug")
    )]
    async fn unprocessed_events(&self, ws: &WorkspaceId, id: &SessionId) -> Result<Vec<Event>, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let rows: Vec<DocRow> = diesel::sql_query(format!(
            "SELECT doc FROM session_events WHERE workspace_id = $1 AND session_id = $2 AND {QUEUED} ORDER BY seq"
        ))
        .bind::<Text, _>(ws.as_str())
        .bind::<Text, _>(id.as_str())
        .load(&mut conn)
        .await
        .map_err(diesel_be)?;
        rows.into_iter().map(|r| parse_doc(r.doc)).collect()
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::session_events::reads::events_page",
        err(Debug, level = "debug")
    )]
    async fn events_page(
        &self,
        ws: &WorkspaceId,
        id: &SessionId,
        filter: &EventFilter,
        page: &Pagination,
    ) -> Result<Vec<Event>, StoreError> {
        self.require_session(ws, id).await?;
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let p = &filter.processed;
        let order = match filter.order {
            Order::Desc => "DESC",
            Order::Asc => "ASC",
        };
        let processed = "(doc->>'processed_at')::timestamptz";
        let rows: Vec<DocRow> = diesel::sql_query(format!(
            "SELECT doc FROM session_events
             WHERE workspace_id = $1 AND session_id = $2
               AND {SETTLED}
               AND (cardinality($3::text[]) = 0 OR doc->>'type' = ANY($3))
               AND ($4::timestamptz IS NULL OR {processed} > $4)
               AND ($5::timestamptz IS NULL OR {processed} >= $5)
               AND ($6::timestamptz IS NULL OR {processed} < $6)
               AND ($7::timestamptz IS NULL OR {processed} <= $7)
               AND (CASE WHEN $10::text IS NULL THEN
                      doc->>'session_thread_id' IS NULL OR doc->>'type' LIKE 'session.%'
                      OR (doc->>'type' = 'agent.tool_use' AND jsonb_typeof(doc->'evaluation') = 'object')
                      OR doc->>'type' = 'agent.custom_tool_use'
                    ELSE doc->>'session_thread_id' = $10 AND doc->>'type' <> 'session.thread_created' END)
             ORDER BY {processed} {order} NULLS LAST, xid {order}, seq {order}
             LIMIT $8 OFFSET $9"
        ))
        .bind::<Text, _>(ws.as_str())
        .bind::<Text, _>(id.as_str())
        .bind::<Array<Text>, _>(&filter.types)
        .bind::<Nullable<Timestamptz>, _>(p.gt.map(|t| t.as_datetime()))
        .bind::<Nullable<Timestamptz>, _>(p.gte.map(|t| t.as_datetime()))
        .bind::<Nullable<Timestamptz>, _>(p.lt.map(|t| t.as_datetime()))
        .bind::<Nullable<Timestamptz>, _>(p.lte.map(|t| t.as_datetime()))
        .bind::<BigInt, _>(page.fetch_limit())
        .bind::<BigInt, _>(page.sql_offset())
        .bind::<Nullable<Text>, _>(filter.thread.as_ref().map(|t| t.as_str()))
        .load(&mut conn)
        .await
        .map_err(diesel_be)?;
        rows.into_iter().map(|r| parse_doc(r.doc)).collect()
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::session_events::reads::processed_since",
        err(Debug, level = "debug")
    )]
    async fn processed_since(
        &self,
        ws: &WorkspaceId,
        id: &SessionId,
        since: Timestamp,
        skip: usize,
        limit: usize,
    ) -> Result<Vec<Event>, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let processed = "(e.doc->>'processed_at')::timestamptz";
        // The session's row joins in, so a session that is gone reads no row at all.
        let rows: Vec<MaybeDoc> = diesel::sql_query(format!(
            "SELECT e.doc FROM sessions s
             LEFT JOIN session_events e
               ON e.workspace_id = s.workspace_id AND e.session_id = s.session_id AND {processed} >= $3
             WHERE s.workspace_id = $1 AND s.session_id = $2
             ORDER BY {processed}, e.xid, e.seq
             LIMIT $4 OFFSET $5"
        ))
        .bind::<Text, _>(ws.as_str())
        .bind::<Text, _>(id.as_str())
        .bind::<Timestamptz, _>(since.as_datetime())
        .bind::<BigInt, _>(i64::try_from(limit).unwrap_or(i64::MAX))
        .bind::<BigInt, _>(i64::try_from(skip).unwrap_or(i64::MAX))
        .load(&mut conn)
        .await
        .map_err(diesel_be)?;
        if rows.is_empty() && skip == 0 {
            return Err(StoreError::NotFound);
        }
        rows.into_iter().filter_map(|r| r.doc).map(parse_doc).collect()
    }
}
