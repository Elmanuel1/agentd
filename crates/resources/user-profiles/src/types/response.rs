use serde::Serialize;
use shared::Page;

use super::{EnforcementStatus, UserProfile, UserProfileId};

/// A profile on the wire: what is stored, and the fields live fills from its
/// own enforcement, which agentd has no source for.
#[derive(Debug, Clone, Serialize)]
pub struct UserProfileResponse {
    #[serde(rename = "type")]
    tag: &'static str,
    #[serde(flatten)]
    profile: UserProfile,
    enforcement_actions: [(); 0],
    enforcement_status: EnforcementStatus,
    programs: Programs,
}

/// The profile's standing in each of live's programs: none.
#[derive(Debug, Clone, Default, Serialize)]
struct Programs {
    cyber: Option<()>,
    efs: Option<()>,
}

impl From<UserProfile> for UserProfileResponse {
    fn from(profile: UserProfile) -> Self {
        Self {
            tag: "user_profile",
            profile,
            enforcement_actions: [],
            enforcement_status: EnforcementStatus::Unrestricted,
            programs: Programs::default(),
        }
    }
}

/// One page of profiles. `next_page` is `null` on the last.
#[derive(Debug, Clone, Serialize)]
pub struct UserProfilePage {
    data: Vec<UserProfileResponse>,
    next_page: Option<String>,
}

impl From<Page<UserProfile>> for UserProfilePage {
    fn from(page: Page<UserProfile>) -> Self {
        Self { data: page.data.into_iter().map(Into::into).collect(), next_page: page.next_page }
    }
}

/// The answer to a delete, which names the profile twice.
#[derive(Debug, Clone, Serialize)]
pub struct DeletedUserProfile {
    id: UserProfileId,
    #[serde(rename = "type")]
    tag: &'static str,
    user_profile_id: UserProfileId,
}

impl From<UserProfileId> for DeletedUserProfile {
    fn from(id: UserProfileId) -> Self {
        Self { id: id.clone(), tag: "user_profile_deleted", user_profile_id: id }
    }
}
