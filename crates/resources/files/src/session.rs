//! The files API as a session's own work token reaches it: the files the
//! session mounts, which it may read and download though no API key can, and
//! the outputs it saves, scoped to the session. Any other file does not
//! exist for it.

use shared::ports::BoxFuture;
use std::future::Future;
use std::sync::Arc;

use bytes::Bytes;
use shared::{ApiError, AuthContext, SessionCaller};

use crate::FilesService;
use crate::service::map_store;
use crate::store::StoreError;
use crate::types::FileMetadata;

/// What the files API asks of sessions.
pub trait SessionFiles: Send + Sync {
    /// The ids of the files `session` mounts.
    fn mounts<'a>(
        &'a self,
        ctx: &'a AuthContext,
        session: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, ApiError>>;
}

/// What an adapter implements to provide [`SessionFiles`]; the methods are documented there.
pub trait NativeSessionFiles: Send + Sync {
    fn mounts(
        &self,
        ctx: &AuthContext,
        session: &str,
    ) -> impl Future<Output = Result<Vec<String>, ApiError>> + Send;
}

impl<T: NativeSessionFiles> SessionFiles for T {
    fn mounts<'a>(
        &'a self,
        ctx: &'a AuthContext,
        session: &'a str,
    ) -> BoxFuture<'a, Result<Vec<String>, ApiError>> {
        Box::pin(NativeSessionFiles::mounts(self, ctx, session))
    }
}

/// The sessions port, as the files routes hold it.
#[derive(Clone)]
pub struct Mounts(pub Arc<dyn SessionFiles>);

impl std::fmt::Debug for Mounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Mounts")
    }
}

impl FilesService {
    /// `GET /v1/files/{id}` from a session's token: one of its outputs or a
    /// file it mounts.
    #[tracing::instrument(skip_all, name = "files.session::metadata_for", err(Debug, level = "debug"))]
    pub async fn metadata_for(
        &self,
        ctx: &AuthContext,
        mounts: &Mounts,
        caller: &SessionCaller,
        raw_id: &str,
    ) -> Result<FileMetadata, ApiError> {
        let meta = self.metadata(ctx, raw_id).await?;
        if meta.is_output_of(&caller.session)
            || mounts.0.mounts(ctx, &caller.session).await?.iter().any(|f| f == raw_id)
        {
            return Ok(meta);
        }
        Err(map_store(StoreError::NotFound, raw_id))
    }

    /// `GET /v1/files/{id}/content` from a session's token: one of its
    /// outputs, or a file it mounts, which a client cannot download.
    #[tracing::instrument(skip_all, name = "files.session::download_for", err(Debug, level = "debug"))]
    pub async fn download_for(
        &self,
        ctx: &AuthContext,
        mounts: &Mounts,
        caller: &SessionCaller,
        raw_id: &str,
    ) -> Result<(FileMetadata, Bytes), ApiError> {
        let meta = self.metadata_for(ctx, mounts, caller, raw_id).await?;
        Ok((meta, self.bytes(ctx, raw_id).await?))
    }

    /// `POST /v1/files` from a session's token: an output, scoped to the
    /// session whatever `scope_id` says, and downloadable, as live serves
    /// outputs. `path` is where under `/mnt/session/outputs/` it was written.
    #[tracing::instrument(skip_all, name = "files.session::upload_for", err(Debug, level = "debug"))]
    pub async fn upload_for(
        &self,
        ctx: &AuthContext,
        caller: &SessionCaller,
        filename: Option<String>,
        path: Option<String>,
        bytes: Bytes,
    ) -> Result<FileMetadata, ApiError> {
        let filename = shared::limits::required("file", filename)?;
        let filename = filename.rsplit(['/', '\\']).next().unwrap_or_default().to_owned();
        if path.as_deref().is_some_and(|p| !stays_inside(p)) {
            return Err(ApiError::invalid_request(
                "path: must be a relative path inside the outputs directory",
            ));
        }
        self.save_output(ctx, &caller.session, &filename, path, bytes).await
    }

    /// `DELETE /v1/files/{id}` from a session's token: its own outputs only.
    #[tracing::instrument(skip_all, name = "files.session::delete_for", err(Debug, level = "debug"))]
    pub async fn delete_for(
        &self,
        ctx: &AuthContext,
        caller: &SessionCaller,
        raw_id: &str,
    ) -> Result<FileMetadata, ApiError> {
        if !self.metadata(ctx, raw_id).await?.is_output_of(&caller.session) {
            return Err(map_store(StoreError::NotFound, raw_id));
        }
        self.delete(ctx, raw_id).await
    }
}

/// Whether `path` names a file below the directory it is relative to.
fn stays_inside(path: &str) -> bool {
    !path.contains('\0') && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

#[cfg(test)]
mod tests {
    use super::stays_inside;

    #[test]
    fn an_output_s_path_stays_inside_the_outputs_directory() {
        for path in ["result.json", "u0/result.json", "u0/verify/a..b.json", "u0/a\\b"] {
            assert!(stays_inside(path), "{path}");
        }
        for path in ["", "/etc/x", "../x", "u0/../../x", "u0//x", "u0/", "./x", "a\0b"] {
            assert!(!stays_inside(path), "{path:?}");
        }
    }
}
