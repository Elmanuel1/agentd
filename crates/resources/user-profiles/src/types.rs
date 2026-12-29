//! User profile wire types.

use serde::{Deserialize, Serialize};
use shared::metadata::MetadataPolicy;
use shared::{ApiError, Id, Metadata, Patch, Resource, Timestamp};

mod details;
mod list;
mod requests;
mod response;

pub use details::{AccountStatus, EntityType, ExternalUserDetails, ExternalUserDetailsParams};
pub use list::{EnforcementStatus, OrderBy, UserProfileList};
pub use requests::{CreateUserProfileRequest, UpdateUserProfileRequest};
pub use response::{DeletedUserProfile, UserProfilePage, UserProfileResponse};

use list::value;
use requests::validate_text;

/// Marker for `uprof_…` ids.
#[derive(Debug, Clone, Copy)]
pub struct UserProfileResource;
impl Resource for UserProfileResource {
    const PREFIX: &'static str = "uprof";
    const LABEL: &'static str = "user profile";
}
/// `Id<UserProfileResource>` alias.
pub type UserProfileId = Id<UserProfileResource>;

/// How the application uses the API for the entity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessType {
    /// An end user of the application's product.
    #[default]
    Application,
    /// A company the application resells API access to.
    Passthrough,
}

impl AccessType {
    fn parse(raw: &str) -> Result<Self, ApiError> {
        value("access_type", raw, "application, passthrough")
    }
}

/// A profile, as stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserProfile {
    /// `uprof_…`.
    pub id: UserProfileId,
    /// How the application uses the API for the entity.
    pub access_type: AccessType,
    /// Created.
    pub created_at: Timestamp,
    /// What the application says of the entity.
    pub external_user_details: ExternalUserDetails,
    /// User metadata.
    pub metadata: Metadata,
    /// The entity's real-world name.
    pub name: Option<String>,
    /// Updated.
    pub updated_at: Timestamp,
}

impl UserProfile {
    /// A new profile, created `now`.
    pub fn new(req: CreateUserProfileRequest, now: Timestamp) -> Result<Self, ApiError> {
        if let Some(key) = req.metadata.0.iter().find_map(|(k, v)| v.is_empty().then_some(k)) {
            return Err(ApiError::invalid_request(format!(
                "invalid metadata: metadata value for key \"{key}\" must not be empty"
            )));
        }
        validate_sent(&req.metadata)?;
        let access_type = match req.access_type {
            Patch::Keep => AccessType::default(),
            Patch::Clear => return Err(ApiError::invalid_request("access_type: value must not be null")),
            Patch::Set(raw) => AccessType::parse(&raw)?,
        };
        let profile = Self {
            id: UserProfileId::generate(),
            access_type,
            created_at: now,
            external_user_details: req.external_user_details.apply(ExternalUserDetails::default(), now)?,
            metadata: req.metadata,
            name: req.name,
            updated_at: now,
        };
        profile.valid()
    }

    /// The profile after `req`, updated `now`.
    pub fn updated(self, req: UpdateUserProfileRequest, now: Timestamp) -> Result<Self, ApiError> {
        let access_type = req.access_type.as_deref().map(AccessType::parse).transpose()?;
        validate_sent(&req.metadata)?;
        let metadata = req.metadata.0.into_iter().map(|(k, v)| (k, Some(v))).collect();
        let profile = Self {
            access_type: access_type.unwrap_or(self.access_type),
            external_user_details: req.external_user_details.apply(self.external_user_details, now)?,
            metadata: self.metadata.merged(Patch::Set(metadata)),
            name: req.name.or(self.name),
            // An update that waited for this one read its time first.
            updated_at: now.max(self.updated_at),
            ..self
        };
        profile.valid()
    }

    fn valid(self) -> Result<Self, ApiError> {
        if let Some(name) = &self.name {
            validate_text("name", name)?;
        }
        self.metadata.validate(MetadataPolicy::capped())?;
        Ok(self)
    }
}

/// Check each key and value as it was sent: the merge drops a key an update
/// removes. The number of keys is checked on the result.
fn validate_sent(sent: &Metadata) -> Result<(), ApiError> {
    if sent.0.iter().any(|(k, v)| k.contains('\0') || v.contains('\0')) {
        return Err(ApiError::invalid_request("invalid metadata: a null character is not allowed"));
    }
    sent.validate(MetadataPolicy::unlimited_entries())
}

#[cfg(test)]
mod tests;
