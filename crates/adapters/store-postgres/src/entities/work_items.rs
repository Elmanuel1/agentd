//! `WorkStore` on Postgres: one `work_items` row per session. A claim takes
//! the oldest queued row of a queue with `FOR UPDATE SKIP LOCKED`; every
//! other write is one guarded `UPDATE … RETURNING`, read again only when it
//! misses, to tell the caller what the item holds.

mod filter;
mod reads;
mod row;
pub(crate) mod stop;

use std::collections::BTreeMap;
use std::time::Duration;

use ::work::store::{Beat, NativeWorkStore, Reach, Scope, StoreError, WorkItem};
use diesel::sql_types::{Array, Jsonb, Nullable, Text, Timestamptz};
use diesel_async::{AsyncConnection, RunQueryDsl};
use shared::{Timestamp, WorkspaceId};

use self::filter::{KEY, REACH, SCOPE, before, binds, keyed};
use self::row::{COLS, Row, first, insert};
use crate::{PgBackend, PooledConnection, diesel_be, pool_be};

#[derive(Debug, Clone)]
pub struct PgWorkStore {
    backend: PgBackend,
}

impl PgWorkStore {
    pub fn new(backend: PgBackend) -> Self {
        Self { backend }
    }
}

impl PgWorkStore {
    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::work_items::write",
        err(Debug, level = "debug")
    )]
    async fn write(&self) -> Result<PooledConnection, StoreError> {
        self.backend.diesel.write().await.map_err(pool_be)
    }
}

impl NativeWorkStore for PgWorkStore {
    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::work_items::queue",
        err(Debug, level = "debug")
    )]
    async fn queue(&self, i: &WorkItem) -> Result<(), StoreError> {
        insert(i).execute(&mut self.write().await?).await.map(|_| ()).map_err(diesel_be)
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::work_items::claim",
        err(Debug, level = "debug")
    )]
    async fn claim(
        &self,
        scope: &Scope,
        reclaim: Duration,
        now: Timestamp,
    ) -> Result<Option<WorkItem>, StoreError> {
        let mut conn = self.write().await?;
        let (ws, env, queue) = binds(scope);
        let owned = |v: Option<&str>| v.map(str::to_owned);
        let (ws, env, queue, free_before) = (owned(ws), owned(env), owned(queue), before(now, reclaim));
        let rows: Vec<Row> = conn
            .transaction::<_, diesel::result::Error, _>(async move |c| {
                let rows: Vec<Row> = diesel::sql_query(format!(
                    "SELECT {COLS} FROM work_items WHERE {SCOPE} AND state = 'queued' \
                         AND (handed_out_at IS NULL OR handed_out_at < $4) \
                         ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED"
                ))
                .bind::<Nullable<Text>, _>(ws.as_deref())
                .bind::<Nullable<Text>, _>(env.as_deref())
                .bind::<Nullable<Text>, _>(queue.as_deref())
                .bind::<Timestamptz, _>(free_before)
                .load(c)
                .await?;
                if let Some(r) = <[Row]>::first(&rows) {
                    diesel::sql_query(format!("UPDATE work_items SET handed_out_at = $3 WHERE {KEY}"))
                        .bind::<Text, _>(&r.workspace_id)
                        .bind::<Text, _>(&r.session_id)
                        .bind::<Timestamptz, _>(now.as_datetime())
                        .execute(c)
                        .await?;
                }
                Ok(rows)
            })
            .await
            .map_err(diesel_be)?;
        Ok(first(rows).map(|i| WorkItem { handed_out_at: Some(now), ..i }))
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::work_items::update_metadata",
        err(Debug, level = "debug")
    )]
    async fn update_metadata(
        &self,
        ws: &WorkspaceId,
        session: &str,
        reach: &Reach,
        set: &BTreeMap<String, String>,
        remove: &[String],
    ) -> Result<Option<WorkItem>, StoreError> {
        let rows: Vec<Row> = keyed(
            format!(
            "UPDATE work_items SET metadata = (metadata || $5) - $6 WHERE {KEY} AND {REACH} RETURNING {COLS}"
        ),
            ws,
            session,
            reach,
        )
        .bind::<Jsonb, _>(serde_json::to_value(set).unwrap_or_default())
        .bind::<Array<Text>, _>(remove)
        .load(&mut self.write().await?)
        .await
        .map_err(diesel_be)?;
        Ok(first(rows))
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::work_items::ack",
        err(Debug, level = "debug")
    )]
    async fn ack(
        &self,
        ws: &WorkspaceId,
        session: &str,
        reach: &Reach,
        now: Timestamp,
        lease_until: Timestamp,
    ) -> Result<Option<WorkItem>, StoreError> {
        let mut conn = self.write().await?;
        let rows: Vec<Row> = keyed(
            format!(
                "UPDATE work_items SET state = 'starting', acknowledged_at = $5, lease_until = $6 \
             WHERE {KEY} AND {REACH} AND state = 'queued' RETURNING {COLS}"
            ),
            ws,
            session,
            reach,
        )
        .bind::<Timestamptz, _>(now.as_datetime())
        .bind::<Timestamptz, _>(lease_until.as_datetime())
        .load(&mut conn)
        .await
        .map_err(diesel_be)?;
        match first(rows) {
            Some(i) => Ok(Some(i)),
            None => Self::reached(&mut conn, ws, session, reach).await,
        }
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::work_items::heartbeat",
        err(Debug, level = "debug")
    )]
    async fn heartbeat(
        &self,
        ws: &WorkspaceId,
        session: &str,
        reach: &Reach,
        beat: &Beat,
    ) -> Result<Option<(WorkItem, bool)>, StoreError> {
        let mut conn = self.write().await?;
        let rows: Vec<Row> = keyed(
            format!(
                "UPDATE work_items SET state = 'active', latest_heartbeat_at = $5, last_heartbeat = $6, \
             lease_until = $7 WHERE {KEY} AND {REACH} AND state NOT IN ('stopping', 'stopped') \
             AND ($8::text IS NULL OR coalesce(last_heartbeat, 'NO_HEARTBEAT') = $8) RETURNING {COLS}"
            ),
            ws,
            session,
            reach,
        )
        .bind::<Timestamptz, _>(beat.at.as_datetime())
        .bind::<Text, _>(&beat.stamp)
        .bind::<Timestamptz, _>(beat.lease_until.as_datetime())
        .bind::<Nullable<Text>, _>(beat.expected.as_deref())
        .load(&mut conn)
        .await
        .map_err(diesel_be)?;
        if let Some(i) = first(rows) {
            return Ok(Some((i, true)));
        }
        Ok(Self::reached(&mut conn, ws, session, reach).await?.map(|i| (i, false)))
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::work_items::stop",
        err(Debug, level = "debug")
    )]
    async fn stop(
        &self,
        ws: &WorkspaceId,
        session: &str,
        reach: &Reach,
        force: bool,
        now: Timestamp,
    ) -> Result<Option<WorkItem>, StoreError> {
        stop::stop(&mut *self.write().await?, ws, session, reach, force, now).await.map_err(diesel_be)
    }
}
