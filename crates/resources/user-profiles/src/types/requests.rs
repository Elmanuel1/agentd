use serde::Deserialize;
use shared::limits::validate_string_len;
use shared::{ApiError, Metadata, Patch, Timestamp};

use super::{AccessType, ExternalUserDetails, ExternalUserDetailsParams, validate_sent};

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

/// `POST /v1/user_profiles` body: every field is optional, and `null` is the
/// same as leaving it out.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CreateUserProfileRequest {
    /// `application` when left out.
    pub access_type: Option<String>,
    /// What the application says of the entity.
    pub external_user_details: Option<ExternalUserDetailsParams>,
    /// User metadata, with no empty value.
    pub metadata: Option<Metadata>,
    /// The entity's real-world name.
    pub name: Option<String>,
}

/// `POST /v1/user_profiles/{id}` body: a field left out keeps its value.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct UpdateUserProfileRequest {
    /// Replace (`null` keeps it).
    pub access_type: Option<String>,
    /// Replace the details sent. No `null`.
    pub external_user_details: Patch<ExternalUserDetailsParams>,
    /// Merge: strings upsert, `""` removes (`null` keeps it).
    pub metadata: Option<Metadata>,
    /// Replace (`null` keeps it).
    pub name: Option<String>,
}

/// An update whose values are all within their limits.
#[derive(Debug, Clone)]
pub struct UserProfileUpdate {
    pub(super) access_type: Option<AccessType>,
    pub(super) external_user_details: ExternalUserDetails,
    pub(super) metadata: Metadata,
    pub(super) name: Option<String>,
    pub(super) at: Timestamp,
}

impl UpdateUserProfileRequest {
    /// Check the body, sent `now`, before its profile is looked up.
    pub fn checked(self, now: Timestamp) -> Result<UserProfileUpdate, ApiError> {
        let details = match self.external_user_details {
            Patch::Keep => ExternalUserDetailsParams::default(),
            Patch::Clear => {
                return Err(ApiError::invalid_request("external_user_details: value must not be null"));
            }
            Patch::Set(details) => details,
        };
        details.refuse_null()?;
        let metadata = self.metadata.unwrap_or_default();
        validate_sent(&metadata)?;
        if let Some(name) = &self.name {
            validate_text("name", name)?;
        }
        Ok(UserProfileUpdate {
            access_type: self.access_type.as_deref().map(AccessType::parse).transpose()?,
            external_user_details: details.checked(now)?,
            metadata,
            name: self.name,
            at: now,
        })
    }
}
