//! The rules on a credential's `auth`: its required fields and its unique key.

use shared::ApiError;

use crate::types::{CredentialAuthInput, CredentialAuthWire};

/// Live requires an env-var credential's `auth.networking` and a refresh's
/// `client_id`, naming each by its nested path (`auth.networking: Field
/// required`), which serde cannot, so they are checked here.
pub(super) fn validate_auth(auth: &CredentialAuthInput) -> Result<(), ApiError> {
    match auth {
        CredentialAuthInput::EnvironmentVariable { networking: None, .. } => {
            Err(ApiError::invalid_request("auth.networking: Field required"))
        }
        CredentialAuthInput::McpOauth { refresh: Some(r), .. } if r.client_id.is_none() => {
            Err(ApiError::invalid_request("auth.refresh.client_id: Field required"))
        }
        _ => Ok(()),
    }
}

/// Whether `stored` holds the key `new` would take: the MCP server URL for
/// either MCP type, the variable name for an environment variable.
pub(super) fn same_key(stored: &CredentialAuthWire, new: &CredentialAuthInput) -> bool {
    match (stored, new) {
        (
            CredentialAuthWire::EnvironmentVariable { secret_name, .. },
            CredentialAuthInput::EnvironmentVariable { .. },
        ) => secret_name == new.unique_key(),
        (CredentialAuthWire::EnvironmentVariable { .. }, _)
        | (_, CredentialAuthInput::EnvironmentVariable { .. }) => false,
        (
            CredentialAuthWire::McpOauth { mcp_server_url, .. }
            | CredentialAuthWire::StaticBearer { mcp_server_url },
            _,
        ) => mcp_server_url == new.unique_key(),
    }
}
