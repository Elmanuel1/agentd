//! User profile business logic.

use std::sync::Arc;

use shared::id::parse_id;
use shared::{ApiError, AuthContext, Timestamp};

use crate::store::{StoreError, UserProfilesStore};
use crate::types::{
    CreateUserProfileRequest, UpdateUserProfileRequest, UserProfile, UserProfileId, UserProfileList,
};

/// User profile service.
pub struct UserProfilesService {
    store: Arc<dyn UserProfilesStore>,
}

impl std::fmt::Debug for UserProfilesService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserProfilesService").finish_non_exhaustive()
    }
}

impl UserProfilesService {
    /// Build with a store.
    pub fn new(store: Arc<dyn UserProfilesStore>) -> Self {
        Self { store }
    }

    /// `POST /v1/user_profiles`: always a new profile, whatever its `reference_id`.
    #[tracing::instrument(skip_all, name = "user.profiles.service::create", err(Debug, level = "debug"))]
    pub async fn create(
        &self,
        ctx: &AuthContext,
        req: CreateUserProfileRequest,
    ) -> Result<UserProfile, ApiError> {
        let profile = UserProfile::new(req, Timestamp::now())?;
        self.store.insert(&ctx.org, profile.clone()).await.map_err(map_store)?;
        Ok(profile)
    }

    /// `GET /v1/user_profiles/{id}`.
    #[tracing::instrument(skip_all, name = "user.profiles.service::get", err(Debug, level = "debug"))]
    pub async fn get(&self, ctx: &AuthContext, raw_id: &str) -> Result<UserProfile, ApiError> {
        self.store.get(&ctx.org, &parse_id(raw_id)?).await.map_err(map_store)
    }

    /// `GET /v1/user_profiles`: the page, and the profile after it when there is one.
    #[tracing::instrument(skip_all, name = "user.profiles.service::list", err(Debug, level = "debug"))]
    pub async fn list(
        &self,
        ctx: &AuthContext,
        list: &UserProfileList,
    ) -> Result<Vec<UserProfile>, ApiError> {
        if list.none {
            return Ok(vec![]);
        }
        self.store.list(&ctx.org, list).await.map_err(map_store)
    }

    /// `POST /v1/user_profiles/{id}`.
    #[tracing::instrument(skip_all, name = "user.profiles.service::update", err(Debug, level = "debug"))]
    pub async fn update(
        &self,
        ctx: &AuthContext,
        raw_id: &str,
        req: UpdateUserProfileRequest,
    ) -> Result<UserProfile, ApiError> {
        let id = parse_id(raw_id)?;
        let update = req.checked(Timestamp::now())?;
        let change = Box::new(move |stored: UserProfile| stored.updated(update));
        self.store.update(&ctx.org, &id, change).await.map_err(map_store)
    }

    /// `DELETE /v1/user_profiles/{id}`. Its sessions keep its id.
    #[tracing::instrument(skip_all, name = "user.profiles.service::delete", err(Debug, level = "debug"))]
    pub async fn delete(&self, ctx: &AuthContext, raw_id: &str) -> Result<UserProfileId, ApiError> {
        let id = parse_id(raw_id)?;
        self.store.delete(&ctx.org, &id).await.map_err(map_store)?;
        Ok(id)
    }

    /// Refuse a profile a request may not name: live answers a malformed id
    /// and one the organization does not have alike, with a 400.
    #[tracing::instrument(skip_all, name = "user.profiles.service::check_named", err(Debug, level = "debug"))]
    pub async fn check_named(&self, ctx: &AuthContext, raw_id: &str) -> Result<(), ApiError> {
        let unknown = || ApiError::invalid_request("anthropic-user-profile-id: user profile not found");
        let id = UserProfileId::parse(raw_id).map_err(|_| unknown())?;
        match self.store.get(&ctx.org, &id).await {
            Ok(_) => Ok(()),
            Err(StoreError::NotFound) => Err(unknown()),
            Err(e) => Err(map_store(e)),
        }
    }
}

fn map_store(e: StoreError) -> ApiError {
    match e {
        StoreError::NotFound => ApiError::not_found("user profile not found"),
        StoreError::Refused(e) => e,
        StoreError::Backend(m) => ApiError::internal(m.to_string()),
    }
}
