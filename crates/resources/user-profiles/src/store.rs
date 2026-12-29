//! User profile persistence — **org-scoped** (shared across workspaces).

use std::future::Future;

use shared::ports::BoxFuture;
use shared::{ApiError, OrgId};

use crate::types::{UserProfile, UserProfileId, UserProfileList};

/// Store-level errors.
#[derive(Debug, Clone, thiserror::Error)]
pub enum StoreError {
    /// No such profile in this org.
    #[error("user profile not found")]
    NotFound,
    /// The change of an update refused the stored profile.
    #[error("user profile update refused: {0}")]
    Refused(#[source] ApiError),
    /// The backing store failed (infrastructure error).
    #[error("store backend: {0}")]
    Backend(#[source] shared::BackendError),
}

/// What an update makes of the stored profile.
pub type Change = Box<dyn FnOnce(UserProfile) -> Result<UserProfile, ApiError> + Send>;

/// Persistence port for user profiles.
pub trait UserProfilesStore: Send + Sync {
    /// Insert a new profile.
    fn insert<'a>(&'a self, org: &'a OrgId, profile: UserProfile) -> BoxFuture<'a, Result<(), StoreError>>;
    /// Fetch one.
    fn get<'a>(
        &'a self,
        org: &'a OrgId,
        id: &'a UserProfileId,
    ) -> BoxFuture<'a, Result<UserProfile, StoreError>>;
    /// Store what `change` makes of a profile, under the row's lock, so
    /// overlapping updates each see the one before.
    fn update<'a>(
        &'a self,
        org: &'a OrgId,
        id: &'a UserProfileId,
        change: Change,
    ) -> BoxFuture<'a, Result<UserProfile, StoreError>>;
    /// Remove one.
    fn delete<'a>(&'a self, org: &'a OrgId, id: &'a UserProfileId) -> BoxFuture<'a, Result<(), StoreError>>;
    /// One page, and the row after it when there is one.
    fn list<'a>(
        &'a self,
        org: &'a OrgId,
        list: &'a UserProfileList,
    ) -> BoxFuture<'a, Result<Vec<UserProfile>, StoreError>>;
}

/// What an adapter implements to provide [`UserProfilesStore`]; the methods are documented there.
pub trait NativeUserProfilesStore: Send + Sync {
    fn insert(
        &self,
        org: &OrgId,
        profile: UserProfile,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;
    fn get(
        &self,
        org: &OrgId,
        id: &UserProfileId,
    ) -> impl Future<Output = Result<UserProfile, StoreError>> + Send;
    fn update(
        &self,
        org: &OrgId,
        id: &UserProfileId,
        change: Change,
    ) -> impl Future<Output = Result<UserProfile, StoreError>> + Send;
    fn delete(&self, org: &OrgId, id: &UserProfileId) -> impl Future<Output = Result<(), StoreError>> + Send;
    fn list(
        &self,
        org: &OrgId,
        list: &UserProfileList,
    ) -> impl Future<Output = Result<Vec<UserProfile>, StoreError>> + Send;
}

impl<T: NativeUserProfilesStore> UserProfilesStore for T {
    fn insert<'a>(&'a self, org: &'a OrgId, profile: UserProfile) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(NativeUserProfilesStore::insert(self, org, profile))
    }
    fn get<'a>(
        &'a self,
        org: &'a OrgId,
        id: &'a UserProfileId,
    ) -> BoxFuture<'a, Result<UserProfile, StoreError>> {
        Box::pin(NativeUserProfilesStore::get(self, org, id))
    }
    fn update<'a>(
        &'a self,
        org: &'a OrgId,
        id: &'a UserProfileId,
        change: Change,
    ) -> BoxFuture<'a, Result<UserProfile, StoreError>> {
        Box::pin(NativeUserProfilesStore::update(self, org, id, change))
    }
    fn delete<'a>(&'a self, org: &'a OrgId, id: &'a UserProfileId) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(NativeUserProfilesStore::delete(self, org, id))
    }
    fn list<'a>(
        &'a self,
        org: &'a OrgId,
        list: &'a UserProfileList,
    ) -> BoxFuture<'a, Result<Vec<UserProfile>, StoreError>> {
        Box::pin(NativeUserProfilesStore::list(self, org, list))
    }
}
