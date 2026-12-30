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
pub use requests::{CreateUserProfileRequest, UpdateUserProfileRequest, UserProfileUpdate};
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
        let metadata = req.metadata.unwrap_or_default();
        if let Some(key) = metadata.0.iter().find_map(|(k, v)| v.is_empty().then_some(k)) {
            return Err(ApiError::invalid_request(format!(
                "invalid metadata: metadata value for key \"{key}\" must not be empty"
            )));
        }
        validate_sent(&metadata)?;
        if let Some(name) = &req.name {
            validate_text("name", name)?;
        }
        Ok(Self {
            id: UserProfileId::generate(),
            access_type: req.access_type.as_deref().map(AccessType::parse).transpose()?.unwrap_or_default(),
            created_at: now,
            external_user_details: req.external_user_details.unwrap_or_default().checked(now)?,
            metadata,
            name: req.name,
            updated_at: now,
        })
    }

    /// The profile after `update`. Only the number of keys it leaves can still be refused.
    pub fn updated(self, update: UserProfileUpdate) -> Result<Self, ApiError> {
        let sent = update.metadata.0.into_iter().map(|(k, v)| (k, Some(v))).collect();
        let metadata = self.metadata.merged(Patch::Set(sent));
        metadata.validate(MetadataPolicy::capped())?;
        Ok(Self {
            access_type: update.access_type.unwrap_or(self.access_type),
            external_user_details: self.external_user_details.replaced(update.external_user_details),
            metadata,
            name: update.name.or(self.name),
            // An update that waited for this one read its time first.
            updated_at: update.at.max(self.updated_at),
            ..self
        })
    }
}

/// Check the metadata as it was sent: the merge drops a key an update removes.
fn validate_sent(sent: &Metadata) -> Result<(), ApiError> {
    if sent.0.iter().any(|(k, v)| k.contains('\0') || v.contains('\0')) {
        return Err(ApiError::invalid_request("invalid metadata: a null character is not allowed"));
    }
    sent.validate(MetadataPolicy::capped())
}

#[cfg(test)]
mod tests;
