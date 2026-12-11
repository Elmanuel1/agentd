//! File business logic, with the live Files API rules and messages.

use std::sync::Arc;

use bytes::Bytes;
use shared::limits::required;
use shared::{ApiError, AuthContext, IdCursor, Timestamp, WorkspaceId};

use crate::store::{FilesStore, StoreError, StoredFile};
use crate::types::{FileId, FileMetadata, FileScope, FileTag};

/// `expires_in_seconds` bounds (live files/10).
const EXPIRES_MIN: i64 = 3600;
const EXPIRES_MAX: i64 = 7_776_000;

/// The files list's filters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileFilter {
    /// Only files in this scope (a session).
    pub scope_id: Option<String>,
    /// Only these files.
    pub ids: Vec<String>,
}

/// Files service.
pub struct FilesService {
    store: Arc<dyn FilesStore>,
}

impl std::fmt::Debug for FilesService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FilesService").finish_non_exhaustive()
    }
}

impl FilesService {
    /// Build with a store.
    pub fn new(store: Arc<dyn FilesStore>) -> Self {
        Self { store }
    }

    /// `POST /v1/files` (multipart). The filename keeps its last path
    /// component only (live files/04); an upload is not downloadable.
    #[tracing::instrument(skip_all, name = "files.service::upload", err(Debug, level = "debug"))]
    pub async fn upload(
        &self,
        ctx: &AuthContext,
        filename: Option<String>,
        mime_type: Option<String>,
        bytes: Bytes,
        scope_id: Option<String>,
        expires_in_seconds: Option<String>,
    ) -> Result<FileMetadata, ApiError> {
        let filename = required("file", filename)?;
        let filename = filename.rsplit(['/', '\\']).next().unwrap_or_default().to_owned();
        let created_at = Timestamp::now();
        let expires_at = match expires_in_seconds {
            None => None,
            Some(raw) => {
                let secs = raw.trim().parse::<i64>().ok().filter(|s| (EXPIRES_MIN..=EXPIRES_MAX).contains(s));
                let secs = secs.ok_or_else(|| {
                    ApiError::invalid_request("expires_in_seconds: must be between 3600 and 7776000")
                })?;
                Some(Timestamp::from_datetime(created_at.as_datetime() + chrono::Duration::seconds(secs)))
            }
        };
        let mime_type = mime_type.unwrap_or_else(|| "application/octet-stream".into());
        let meta = FileMetadata {
            created_at,
            downloadable: false,
            expires_at,
            filename,
            id: FileId::generate(),
            mime_type,
            size_bytes: bytes.len() as u64,
            tag: FileTag::File,
            scope: None,
        };
        self.insert(ctx, meta, bytes, scope_id).await
    }

    #[tracing::instrument(skip_all, name = "files.service::insert", err(Debug, level = "debug"))]
    async fn insert(
        &self,
        ctx: &AuthContext,
        meta: FileMetadata,
        bytes: Bytes,
        scope_id: Option<String>,
    ) -> Result<FileMetadata, ApiError> {
        self.store
            .insert(&ctx.workspace, StoredFile { meta: meta.clone(), bytes, scope_id })
            .await
            .map_err(|e| map_store(e, meta.id.as_str()))?;
        Ok(meta)
    }

    /// Keep a file a session wrote to `/mnt/session/outputs/`: scoped to the
    /// session and downloadable, as live serves outputs.
    #[tracing::instrument(skip_all, name = "files.service::save_output", err(Debug, level = "debug"))]
    pub async fn save_output(
        &self,
        ctx: &AuthContext,
        session_id: &str,
        filename: &str,
        bytes: Bytes,
    ) -> Result<FileMetadata, ApiError> {
        let mime = match filename.rsplit_once('.').map(|(_, ext)| ext) {
            Some("json") => "application/json",
            Some("txt" | "md" | "csv") => "text/plain",
            Some("pdf") => "application/pdf",
            _ => "application/octet-stream",
        };
        let meta = FileMetadata {
            created_at: Timestamp::now(),
            downloadable: true,
            expires_at: None,
            filename: filename.to_owned(),
            id: FileId::generate(),
            mime_type: mime.into(),
            size_bytes: bytes.len() as u64,
            tag: FileTag::File,
            scope: Some(FileScope::Session { id: session_id.to_owned() }),
        };
        self.insert(ctx, meta, bytes, Some(session_id.to_owned())).await
    }

    /// `GET /v1/files/{id}`; an expired file is not found.
    #[tracing::instrument(skip_all, name = "files.service::metadata", err(Debug, level = "debug"))]
    pub async fn metadata(&self, ctx: &AuthContext, raw_id: &str) -> Result<FileMetadata, ApiError> {
        Ok(self.live(&ctx.workspace, raw_id).await?.meta)
    }

    /// `GET /v1/files/{id}/content`. Live (files/14): an uploaded file is not
    /// downloadable; only tool outputs are.
    #[tracing::instrument(skip_all, name = "files.service::download", err(Debug, level = "debug"))]
    pub async fn download(&self, ctx: &AuthContext, raw_id: &str) -> Result<(FileMetadata, Bytes), ApiError> {
        let file = self.live(&ctx.workspace, raw_id).await?;
        if !file.meta.downloadable {
            let mut e = ApiError::invalid_request(format!(
                "File `{raw_id}` is not downloadable. Only files generated by a tool (for example, the code \
                 execution tool) can be downloaded."
            ));
            e.extra.insert("details".into(), serde_json::json!({"error_code": "file_not_downloadable"}));
            return Err(e);
        }
        Ok((file.meta, self.bytes(ctx, raw_id).await?))
    }

    /// A file's bytes whether or not the API lets them be downloaded: what a
    /// session mounts in its sandbox.
    #[tracing::instrument(skip_all, name = "files.service::content", err(Debug, level = "debug"))]
    pub async fn content(&self, ctx: &AuthContext, raw_id: &str) -> Result<(FileMetadata, Bytes), ApiError> {
        let file = self.live(&ctx.workspace, raw_id).await?;
        Ok((file.meta, self.bytes(ctx, raw_id).await?))
    }

    #[tracing::instrument(skip_all, name = "files.service::bytes", err(Debug, level = "debug"))]
    pub(crate) async fn bytes(&self, ctx: &AuthContext, raw_id: &str) -> Result<Bytes, ApiError> {
        let id = parse_id(raw_id)?;
        self.store.content(&ctx.workspace, &id).await.map_err(|e| map_store(e, raw_id))
    }

    /// `GET /v1/files`: one id-cursor page and whether more remain, newest
    /// first; the store leaves expired files out.
    #[tracing::instrument(skip_all, name = "files.service::list", err(Debug, level = "debug"))]
    pub async fn list(
        &self,
        ctx: &AuthContext,
        filter: &FileFilter,
        cursor: &IdCursor,
    ) -> Result<(Vec<FileMetadata>, bool), ApiError> {
        let (files, has_more) =
            self.store.list(&ctx.workspace, filter, cursor).await.map_err(|e| map_store(e, ""))?;
        Ok((files.into_iter().map(|f| f.meta).collect(), has_more))
    }

    /// `DELETE /v1/files/{id}`.
    #[tracing::instrument(skip_all, name = "files.service::delete", err(Debug, level = "debug"))]
    pub async fn delete(&self, ctx: &AuthContext, raw_id: &str) -> Result<FileMetadata, ApiError> {
        let id = parse_id(raw_id)?;
        self.store.delete(&ctx.workspace, &id).await.map(|f| f.meta).map_err(|e| map_store(e, raw_id))
    }

    /// A rubric file's text, which the loop's grader reads in the session's
    /// workspace.
    #[tracing::instrument(skip_all, name = "files.service::text", err(Debug, level = "debug"))]
    pub async fn text(&self, ws: &WorkspaceId, raw_id: &str) -> Result<String, ApiError> {
        let file = self.live(ws, raw_id).await?;
        let bytes = self.store.content(ws, &file.meta.id).await.map_err(|e| map_store(e, raw_id))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    #[tracing::instrument(skip_all, name = "files.service::live", err(Debug, level = "debug"))]
    async fn live(&self, ws: &WorkspaceId, raw_id: &str) -> Result<StoredFile, ApiError> {
        let id = parse_id(raw_id)?;
        let file = self.store.get(ws, &id).await.map_err(|e| map_store(e, raw_id))?;
        if file.meta.expired(Timestamp::now()) {
            return Err(map_store(StoreError::NotFound, raw_id));
        }
        Ok(file)
    }
}

/// Live (files/31): a malformed id is a 400 naming the prefix.
fn parse_id(raw: &str) -> Result<FileId, ApiError> {
    FileId::parse(raw).map_err(|_| ApiError::invalid_request("File id must have `file_` prefix."))
}

/// Live (files/30): ``File `file_…` not found.``
pub(crate) fn map_store(e: StoreError, raw_id: &str) -> ApiError {
    match e {
        StoreError::NotFound => ApiError::not_found(format!("File `{raw_id}` not found.")),
        StoreError::Backend(m) => ApiError::internal(m.to_string()),
    }
}
