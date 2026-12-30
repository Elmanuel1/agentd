//! `FilesStore` — metadata in Postgres (Diesel), **bytes in S3** (via
//! blobs-s3). The database never holds file contents. Key `{ws}/{file_id}`.

use std::sync::Arc;

use ::files::FileFilter;
use ::files::store::{NativeFilesStore, StoreError, StoredFile};
use ::files::types::{FileId, FileMetadata};
use bytes::Bytes;
use chrono::{DateTime, Utc};
use diesel::{BoolExpressionMethods, ExpressionMethods, OptionalExtension, QueryDsl};
use diesel_async::RunQueryDsl;
use serde::{Deserialize, Serialize};
use shared::ports::blobs::BlobStore;
use shared::{IdCursor, WorkspaceId};

use crate::schema::files;
use crate::{PgBackend, blob_be, diesel_be, parse_doc, pool_be, to_doc};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FileDoc {
    meta: FileMetadata,
    scope_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path: Option<String>,
}

/// Postgres metadata + S3 bytes.
#[derive(Clone)]
pub struct PgFilesStore {
    backend: PgBackend,
    blobs: Arc<dyn BlobStore>,
}

impl std::fmt::Debug for PgFilesStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgFilesStore").finish_non_exhaustive()
    }
}

impl PgFilesStore {
    /// Build with a Postgres backend (metadata) and a blob store (bytes).
    pub fn new(backend: PgBackend, blobs: Arc<dyn BlobStore>) -> Self {
        Self { backend, blobs }
    }

    fn key(ws: &WorkspaceId, id: &FileId) -> String {
        super::blob_keys::file(ws.as_str(), id.as_str())
    }
}

#[derive(diesel::Insertable)]
#[diesel(table_name = files)]
struct NewFile {
    workspace_id: String,
    file_id: String,
    filename: String,
    scope_id: Option<String>,
    size_bytes: i64,
    created_at: DateTime<Utc>,
    doc: serde_json::Value,
}

/// A file's row as the store hands it out, without its bytes.
fn stored(doc: serde_json::Value) -> Result<StoredFile, StoreError> {
    let doc: FileDoc = parse_doc(doc)?;
    Ok(StoredFile { meta: doc.meta, bytes: Bytes::new(), scope_id: doc.scope_id, path: doc.path })
}

impl NativeFilesStore for PgFilesStore {
    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::files::insert",
        err(Debug, level = "debug")
    )]
    async fn insert(&self, ws: &WorkspaceId, f: StoredFile) -> Result<(), StoreError> {
        // Bytes → S3 first, then metadata → Postgres.
        self.blobs.put(&Self::key(ws, &f.meta.id), f.bytes.clone()).await.map_err(blob_be)?;
        let doc = FileDoc { meta: f.meta.clone(), scope_id: f.scope_id.clone(), path: f.path.clone() };
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        diesel::insert_into(files::table)
            .values(NewFile {
                workspace_id: ws.as_str().to_owned(),
                file_id: f.meta.id.as_str().to_owned(),
                filename: f.meta.filename.clone(),
                scope_id: f.scope_id.clone(),
                size_bytes: f.meta.size_bytes as i64,
                created_at: f.meta.created_at.as_datetime(),
                doc: to_doc(&doc)?,
            })
            .execute(&mut conn)
            .await
            .map_err(diesel_be)?;
        Ok(())
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::files::get",
        err(Debug, level = "debug")
    )]
    async fn get(&self, ws: &WorkspaceId, id: &FileId) -> Result<StoredFile, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let doc: Option<serde_json::Value> = files::table
            .filter(files::workspace_id.eq(ws.as_str()))
            .filter(files::file_id.eq(id.as_str()))
            .select(files::doc)
            .first(&mut conn)
            .await
            .optional()
            .map_err(diesel_be)?;
        stored(doc.ok_or(StoreError::NotFound)?)
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::files::content",
        err(Debug, level = "debug")
    )]
    async fn content(&self, ws: &WorkspaceId, id: &FileId) -> Result<Bytes, StoreError> {
        self.blobs.get(&Self::key(ws, id)).await.map_err(blob_be)
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::files::delete",
        err(Debug, level = "debug")
    )]
    async fn delete(&self, ws: &WorkspaceId, id: &FileId) -> Result<StoredFile, StoreError> {
        let doc: Option<serde_json::Value> = {
            let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
            diesel::delete(
                files::table
                    .filter(files::workspace_id.eq(ws.as_str()))
                    .filter(files::file_id.eq(id.as_str())),
            )
            .returning(files::doc)
            .get_result(&mut conn)
            .await
            .optional()
            .map_err(diesel_be)?
        };
        let existing = stored(doc.ok_or(StoreError::NotFound)?)?;
        // The pooled connection is back before the object-store round trip.
        self.blobs.delete(&Self::key(ws, id)).await.map_err(blob_be)?;
        Ok(existing)
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::files::list",
        err(Debug, level = "debug")
    )]
    async fn list(
        &self,
        ws: &WorkspaceId,
        filter: &FileFilter,
        cursor: &IdCursor,
    ) -> Result<(Vec<StoredFile>, bool), StoreError> {
        let scope_id = filter.scope_id.as_deref();
        // Metadata-only list — no S3 round-trips. The id-cursor is pushed into
        // SQL as a keyset on the total order (created_at DESC, file_id DESC):
        // resolve each bound id to its sort key, then fetch limit+1 rows.
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;

        // Resolve a cursor id to its (created_at, file_id) sort key. A missing
        // id yields None (a no-op bound), matching the Files API.
        #[tracing::instrument(
            skip_all,
            name = "store.postgres.entities::files::sort_key",
            err(Debug, level = "debug")
        )]
        async fn sort_key(
            conn: &mut diesel_async::pooled_connection::deadpool::Object<diesel_async::AsyncPgConnection>,
            ws: &WorkspaceId,
            scope_id: Option<&str>,
            id: &str,
        ) -> Result<Option<(DateTime<Utc>, String)>, StoreError> {
            let mut q = files::table
                .filter(files::workspace_id.eq(ws.as_str()))
                .filter(files::file_id.eq(id.to_owned()))
                .into_boxed();
            if let Some(s) = scope_id {
                q = q.filter(files::scope_id.eq(s.to_owned()));
            }
            q.select((files::created_at, files::file_id)).first(conn).await.optional().map_err(diesel_be)
        }

        let after_key = match (&cursor.after_id, cursor.after_created) {
            (Some(a), Some(t)) => Some((t.as_datetime(), a.clone())),
            (Some(a), None) => sort_key(&mut conn, ws, scope_id, a).await?,
            (None, _) => None,
        };
        let before_key = match &cursor.before_id {
            Some(b) => sort_key(&mut conn, ws, scope_id, b).await?,
            None => None,
        };

        let mut q = files::table.filter(files::workspace_id.eq(ws.as_str())).into_boxed();
        if let Some(s) = scope_id {
            q = q.filter(files::scope_id.eq(s.to_owned()));
        }
        if !filter.ids.is_empty() {
            q = q.filter(files::file_id.eq_any(filter.ids.clone()));
        }
        q = q.filter(diesel::dsl::sql::<diesel::sql_types::Bool>(
            "(doc->>'expires_at' IS NULL OR (doc->>'expires_at')::timestamptz > now())",
        ));
        // Keyset: strictly-after the cursor in DESC order = a smaller sort key.
        if let Some((ca, fid)) = after_key {
            q = q.filter(files::created_at.lt(ca).or(files::created_at.eq(ca).and(files::file_id.lt(fid))));
        }
        if let Some((ca, fid)) = before_key {
            q = q.filter(files::created_at.gt(ca).or(files::created_at.eq(ca).and(files::file_id.gt(fid))));
        }
        let docs: Vec<serde_json::Value> = q
            .order((files::created_at.desc(), files::file_id.desc()))
            .select(files::doc)
            .limit(cursor.fetch_limit())
            .load(&mut conn)
            .await
            .map_err(diesel_be)?;
        let mut rows: Vec<StoredFile> = docs.into_iter().map(stored).collect::<Result<_, StoreError>>()?;
        let has_more = rows.len() > cursor.limit;
        rows.truncate(cursor.limit);
        Ok((rows, has_more))
    }
}
