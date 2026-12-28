//! The name a model provider knows the person behind a call by.

use sessions::types::Session;
use shared::WorkspaceId;
use shared::hash::content_sha256;

/// The session metadata key an application names its user with.
const USER_ID: &str = "user_id";

/// The person `session` runs for, hashed; the session itself when its
/// metadata names nobody. Providers block abuse by this value, so one that
/// people share would let one person's block stop them all.
pub(super) fn end_user(ws: &WorkspaceId, session: &Session) -> String {
    let person = session.metadata.0.get(USER_ID).filter(|id| !id.trim().is_empty());
    let who = match person {
        Some(id) => format!("user:{id}"),
        None => format!("session:{}", session.id),
    };
    content_sha256(format!("{}/{who}", ws.as_str()).as_bytes())
}

#[cfg(test)]
mod tests;
