//! `SkillVersionsStore` on Postgres via Diesel: a skill's version rows (the
//! version id lives in `doc`) and their bundles in object storage.

use std::sync::Arc;

use ::skills::{SkillId, SkillVersion, SkillVersionsStore, StoreError, VersionRef};
use async_trait::async_trait;
use bytes::Bytes;
use diesel::{ExpressionMethods, QueryDsl};
use diesel_async::{AsyncConnection, RunQueryDsl};
use shared::ports::blobs::BlobStore;
use shared::{Pagination, WorkspaceId};

use super::skills::{PgSkillsStore, version_col};

mod latest;
mod listed;

use crate::schema::skill_versions;
use crate::{PgBackend, blob_be, diesel_be, parse_doc, pool_be, to_doc};
use latest::{locked_latest, set_latest};

/// Postgres-backed skill versions store (Diesel).
#[derive(Clone)]
pub struct PgSkillVersionsStore {
    backend: PgBackend,
    blobs: Arc<dyn BlobStore>,
}

impl std::fmt::Debug for PgSkillVersionsStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgSkillVersionsStore").finish_non_exhaustive()
    }
}

impl PgSkillVersionsStore {
    /// Wrap a backend + blob store.
    pub fn new(backend: PgBackend, blobs: Arc<dyn BlobStore>) -> Self {
        Self { backend, blobs }
    }
}

#[async_trait]
impl SkillVersionsStore for PgSkillVersionsStore {
    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::skill_versions::versions",
        err(Debug, level = "debug")
    )]
    async fn versions(
        &self,
        ws: &WorkspaceId,
        id: &SkillId,
        page: &Pagination,
        oldest_first: bool,
    ) -> Result<Vec<SkillVersion>, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let q = skill_versions::table
            .filter(skill_versions::workspace_id.eq(ws.as_str()))
            .filter(skill_versions::skill_id.eq(id.as_str()))
            .into_boxed();
        let q = if oldest_first {
            q.order(skill_versions::version.asc())
        } else {
            q.order(skill_versions::version.desc())
        };
        let docs: Vec<serde_json::Value> = q
            .select(skill_versions::doc)
            .limit(page.fetch_limit())
            .offset(page.sql_offset())
            .load(&mut conn)
            .await
            .map_err(diesel_be)?;
        docs.into_iter().map(parse_doc).collect()
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::skill_versions::add",
        err(Debug, level = "debug")
    )]
    async fn add(&self, ws: &WorkspaceId, version: SkillVersion, bundle: Bytes) -> Result<(), StoreError> {
        let key = PgSkillsStore::key(ws, &version.skill_id, version.id.as_str());
        self.blobs.put(&key, bundle).await.map_err(blob_be)?;
        let doc = to_doc(&version)?;
        let latest = to_doc(&serde_json::json!({
            "latest_version": version.version,
            "latest_version_id": version.id,
            "updated_at": version.created_at,
        }))?;
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        let added = conn
            .transaction::<_, diesel::result::Error, _>(async move |c| {
                // The skill's row lock orders its version writes.
                let Some(current) = locked_latest(c, ws, &version.skill_id).await? else {
                    return Ok(Err(StoreError::SkillNotFound));
                };
                diesel::insert_into(skill_versions::table)
                    .values((
                        skill_versions::workspace_id.eq(ws.as_str()),
                        skill_versions::skill_id.eq(version.skill_id.as_str()),
                        skill_versions::version.eq(version_col(&version.version)),
                        skill_versions::created_at.eq(version.created_at.as_datetime()),
                        skill_versions::doc.eq(doc),
                    ))
                    .execute(c)
                    .await?;
                if version_col(&version.version) > version_col(&current.0) {
                    set_latest(c, ws, &version.skill_id, latest).await?;
                }
                Ok(Ok(()))
            })
            .await
            .map_err(diesel_be)
            .and_then(|r| r);
        drop(conn);
        if added.is_err() {
            let _ = self.blobs.delete(&key).await;
        }
        added
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::skill_versions::get",
        err(Debug, level = "debug")
    )]
    async fn get(
        &self,
        ws: &WorkspaceId,
        id: &SkillId,
        which: &VersionRef,
    ) -> Result<SkillVersion, StoreError> {
        let mut found = listed::listed(&self.backend, ws, &[(id.clone(), which.clone())]).await?;
        found.pop().ok_or(StoreError::VersionNotFound)
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::skill_versions::listed",
        err(Debug, level = "debug")
    )]
    async fn listed(
        &self,
        ws: &WorkspaceId,
        refs: &[(SkillId, VersionRef)],
    ) -> Result<Vec<SkillVersion>, StoreError> {
        listed::listed(&self.backend, ws, refs).await
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::skill_versions::count",
        err(Debug, level = "debug")
    )]
    async fn count(&self, ws: &WorkspaceId, id: &SkillId) -> Result<usize, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let n: i64 = skill_versions::table
            .filter(skill_versions::workspace_id.eq(ws.as_str()))
            .filter(skill_versions::skill_id.eq(id.as_str()))
            .count()
            .get_result(&mut conn)
            .await
            .map_err(diesel_be)?;
        Ok(usize::try_from(n).unwrap_or_default())
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::skill_versions::bundle",
        err(Debug, level = "debug")
    )]
    async fn bundle(&self, ws: &WorkspaceId, version: &SkillVersion) -> Result<Bytes, StoreError> {
        self.blobs.get(&PgSkillsStore::key(ws, &version.skill_id, version.id.as_str())).await.map_err(blob_be)
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::skill_versions::delete_version",
        err(Debug, level = "debug")
    )]
    async fn delete_version(&self, ws: &WorkspaceId, version: &SkillVersion) -> Result<(), StoreError> {
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        let now = to_doc(&shared::Timestamp::now())?;
        let deleted = conn
            .transaction::<_, diesel::result::Error, _>(async move |c| {
                // Under the skill's row lock, the count cannot change
                // before the delete: two deletes cannot both pass it.
                let Some((_, latest_id)) = locked_latest(c, ws, &version.skill_id).await? else {
                    return Ok(Err(StoreError::SkillNotFound));
                };
                let mine = skill_versions::table
                    .filter(skill_versions::workspace_id.eq(ws.as_str()))
                    .filter(skill_versions::skill_id.eq(version.skill_id.as_str()));
                if mine.count().get_result::<i64>(c).await? <= 1 {
                    return Ok(Err(StoreError::OnlyVersion));
                }
                let gone =
                    diesel::delete(mine.filter(skill_versions::version.eq(version_col(&version.version))))
                        .execute(c)
                        .await?;
                if gone == 0 {
                    return Ok(Err(StoreError::VersionNotFound));
                }
                if latest_id.as_deref() == Some(version.id.as_str()) {
                    let newest: serde_json::Value = mine
                        .order(skill_versions::version.desc())
                        .select(skill_versions::doc)
                        .first(c)
                        .await?;
                    let patch = serde_json::json!({
                        "latest_version": newest.get("version"),
                        "latest_version_id": newest.get("id"),
                        "updated_at": now,
                    });
                    set_latest(c, ws, &version.skill_id, patch).await?;
                }
                Ok(Ok(()))
            })
            .await
            .map_err(diesel_be)
            .and_then(|r| r);
        drop(conn);
        deleted?;
        let key = PgSkillsStore::key(ws, &version.skill_id, version.id.as_str());
        self.blobs.delete(&key).await.map_err(blob_be)
    }
}
