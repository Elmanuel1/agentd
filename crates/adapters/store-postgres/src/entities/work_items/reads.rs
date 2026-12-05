//! The reads of [`PgWorkStore`].

use std::time::Duration;

use ::work::store::{Counts, NativeWorkReads, Reach, Scope, StoreError, WorkItem};
use diesel::sql_types::{BigInt, Nullable, Text, Timestamptz};
use diesel_async::RunQueryDsl;
use shared::{OrgId, Pagination, Timestamp, WorkspaceId};

use super::PgWorkStore;
use super::filter::{SCOPE, before, binds};
use super::row::{COLS, CountsRow, OwnerRow, Row, first, item};
use crate::{diesel_be, pool_be};

impl NativeWorkReads for PgWorkStore {
    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::work_items::reads::get",
        err(Debug, level = "debug")
    )]
    async fn get(
        &self,
        ws: &WorkspaceId,
        session: &str,
        reach: &Reach,
    ) -> Result<Option<WorkItem>, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        Self::reached(&mut conn, ws, session, reach).await
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::work_items::reads::find_on_queue",
        err(Debug, level = "debug")
    )]
    async fn find_on_queue(&self, queue: &str, session: &str) -> Result<Option<WorkItem>, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let rows: Vec<Row> =
            diesel::sql_query(format!("SELECT {COLS} FROM work_items WHERE queue = $1 AND session_id = $2"))
                .bind::<Text, _>(queue)
                .bind::<Text, _>(session)
                .load(&mut conn)
                .await
                .map_err(diesel_be)?;
        Ok(first(rows))
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::work_items::reads::list",
        err(Debug, level = "debug")
    )]
    async fn list(&self, scope: &Scope, page: &Pagination) -> Result<Vec<WorkItem>, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let (ws, env, queue) = binds(scope);
        let rows: Vec<Row> = diesel::sql_query(format!(
            "SELECT {COLS} FROM work_items WHERE {SCOPE} ORDER BY created_at DESC, session_id DESC LIMIT $4 OFFSET $5"
        ))
        .bind::<Nullable<Text>, _>(ws)
        .bind::<Nullable<Text>, _>(env)
        .bind::<Nullable<Text>, _>(queue)
        .bind::<BigInt, _>(page.fetch_limit())
        .bind::<BigInt, _>(page.sql_offset())
        .load(&mut conn)
        .await
        .map_err(diesel_be)?;
        Ok(rows.into_iter().map(item).collect())
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::work_items::reads::counts",
        err(Debug, level = "debug")
    )]
    async fn counts(&self, scope: &Scope, reclaim: Duration, now: Timestamp) -> Result<Counts, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let (ws, env, queue) = binds(scope);
        let out: CountsRow = diesel::sql_query(format!(
            "SELECT count(*) FILTER (WHERE handed_out_at IS NULL OR handed_out_at < $4) AS depth, \
             count(*) FILTER (WHERE handed_out_at >= $4) AS pending, min(created_at) AS oldest \
             FROM work_items WHERE state = 'queued' AND {SCOPE}"
        ))
        .bind::<Nullable<Text>, _>(ws)
        .bind::<Nullable<Text>, _>(env)
        .bind::<Nullable<Text>, _>(queue)
        .bind::<Timestamptz, _>(before(now, reclaim))
        .get_result(&mut conn)
        .await
        .map_err(diesel_be)?;
        Ok(Counts {
            depth: u64::try_from(out.depth).unwrap_or_default(),
            pending: u64::try_from(out.pending).unwrap_or_default(),
            oldest_queued_at: out.oldest.map(Timestamp::from_datetime),
        })
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::work_items::reads::runtime_owner",
        err(Debug, level = "debug")
    )]
    async fn runtime_owner(&self, environment: &str) -> Result<Option<(OrgId, WorkspaceId)>, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let rows: Vec<OwnerRow> = diesel::sql_query(
            "SELECT org_id, workspace_id FROM work_items WHERE environment_id = $1 AND queue = 'runtime' LIMIT 1",
        )
        .bind::<Text, _>(environment)
        .load(&mut conn)
        .await
        .map_err(diesel_be)?;
        Ok(rows.into_iter().next().map(|r| (OrgId::new(r.org_id), WorkspaceId::new(r.workspace_id))))
    }
}
