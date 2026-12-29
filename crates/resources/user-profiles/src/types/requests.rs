use serde::Deserialize;
use shared::limits::validate_string_len;
use shared::{ApiError, Metadata, MetadataPatch, Patch};

use super::{AccessType, ExternalUserDetailsParams};

/// The longest name, hash or reference.
const TEXT_MAX: usize = 255;

/// A name, hash or reference: 1 to 255 characters, and none that Postgres
/// cannot store.
pub(super) fn validate_text(field: &str, value: &str) -> Result<(), ApiError> {
    if value.contains('\0') {
        return Err(ApiError::invalid_request(format!("{field}: value must not hold a null character")));
    }
    validate_string_len(field, value, 1, TEXT_MAX)
}

/// `POST /v1/user_profiles` body: every field is optional.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CreateUserProfileRequest {
    /// `application` when left out; not `null`.
    pub access_type: AccessType,
    /// What the application says of the entity.
    pub external_user_details: ExternalUserDetailsParams,
    /// User metadata, with no empty value.
    pub metadata: Metadata,
    /// The entity's real-world name.
    pub name: Option<String>,
}

/// `POST /v1/user_profiles/{id}` body: a field left out keeps its value.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct UpdateUserProfileRequest {
    /// Replace (`null` keeps it).
    pub access_type: Option<AccessType>,
    /// Replace the details sent.
    pub external_user_details: ExternalUserDetailsParams,
    /// Merge: strings upsert, `""` removes.
    pub metadata: Patch<MetadataPatch>,
    /// Replace (`null` keeps it).
    pub name: Option<String>,
}
