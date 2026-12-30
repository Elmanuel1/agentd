//! Axum routes for `/v1/user_profiles`.

use std::sync::Arc;

use axum::extract::{Extension, Path};
use axum::routing::{get, post};
use axum::{Json, Router};
use shared::{ApiJson, AuthContext, ListQuery, Page, RouteError};

use crate::service::UserProfilesService;
use crate::types::{
    CreateUserProfileRequest, DeletedUserProfile, UpdateUserProfileRequest, UserProfileList, UserProfilePage,
    UserProfileResponse,
};

/// Build the `/v1/user_profiles` router.
pub fn router() -> Router {
    Router::new()
        .route("/v1/user_profiles", post(create).get(list))
        .route("/v1/user_profiles/{id}", get(get_one).post(update).delete(delete))
}

#[tracing::instrument(skip_all, name = "user.profiles.routes::create", err(Debug, level = "debug"))]
async fn create(
    Extension(svc): Extension<Arc<UserProfilesService>>,
    Extension(ctx): Extension<AuthContext>,
    ApiJson(body): ApiJson<CreateUserProfileRequest>,
) -> Result<Json<UserProfileResponse>, RouteError> {
    Ok(Json(svc.create(&ctx, body).await?.into()))
}

#[tracing::instrument(skip_all, name = "user.profiles.routes::list", err(Debug, level = "debug"))]
async fn list(
    Extension(svc): Extension<Arc<UserProfilesService>>,
    Extension(ctx): Extension<AuthContext>,
    query: ListQuery,
) -> Result<Json<UserProfilePage>, RouteError> {
    let list = UserProfileList::parse(&query)?;
    Ok(Json(Page::from_fetched(svc.list(&ctx, &list).await?, &list.page).into()))
}

#[tracing::instrument(skip_all, name = "user.profiles.routes::get_one", err(Debug, level = "debug"))]
async fn get_one(
    Extension(svc): Extension<Arc<UserProfilesService>>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<String>,
) -> Result<Json<UserProfileResponse>, RouteError> {
    Ok(Json(svc.get(&ctx, &id).await?.into()))
}

#[tracing::instrument(skip_all, name = "user.profiles.routes::update", err(Debug, level = "debug"))]
async fn update(
    Extension(svc): Extension<Arc<UserProfilesService>>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<UpdateUserProfileRequest>,
) -> Result<Json<UserProfileResponse>, RouteError> {
    Ok(Json(svc.update(&ctx, &id, body).await?.into()))
}

#[tracing::instrument(skip_all, name = "user.profiles.routes::delete", err(Debug, level = "debug"))]
async fn delete(
    Extension(svc): Extension<Arc<UserProfilesService>>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<String>,
) -> Result<Json<DeletedUserProfile>, RouteError> {
    Ok(Json(svc.delete(&ctx, &id).await?.into()))
}
