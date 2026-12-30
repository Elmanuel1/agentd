//! Axum routes for `/v1/sessions`; events and the stream, resources and
//! threads each have a file under `routes/`.

use std::sync::Arc;

use axum::extract::{Extension, Path};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use shared::page::filters::{CreatedRange, bool_param};
use shared::{
    ApiError, ApiJson, AuthContext, Deleted, EnvironmentCaller, ListQuery, ListSpec, Order, Page, RouteError,
};

use crate::service::SessionsService;
use crate::store::SessionFilter;
use crate::types::{CreateSessionRequest, SessionStatus, UpdateSessionRequest};

mod events;
mod resources;
mod threads;

/// The sessions list.
const LIST: ListSpec = ListSpec::managed(&[
    "agent_id",
    "agent_version",
    "created_at[gt]",
    "created_at[gte]",
    "created_at[lt]",
    "created_at[lte]",
    "deployment_id",
    "include_archived",
    "memory_store_id",
    "order",
    "statuses",
    "statuses[]",
]);

/// Build the sessions router.
pub fn router() -> Router {
    let sessions = Router::new()
        .route("/v1/sessions", post(create).get(list))
        .route("/v1/sessions/{id}", get(get_one).post(update).delete(delete))
        .route("/v1/sessions/{id}/archive", post(archive));
    sessions.merge(events::router()).merge(resources::router()).merge(threads::router())
}

/// Names the user profile the session is for. Live reads it on model
/// requests; agentd reads it on the session that makes them.
const USER_PROFILE: &str = "anthropic-user-profile-id";

#[tracing::instrument(skip_all, name = "sessions.routes::create", err(Debug, level = "debug"))]
async fn create(
    Extension(svc): Extension<Arc<SessionsService>>,
    Extension(ctx): Extension<AuthContext>,
    headers: HeaderMap,
    ApiJson(mut body): ApiJson<CreateSessionRequest>,
) -> Result<Response, RouteError> {
    let mut profiles = headers.get_all(USER_PROFILE).iter();
    if let Some(id) = profiles.next() {
        let id = id.to_str().map_err(|_| {
            ApiError::invalid_request(format!("{USER_PROFILE}: value must be a user profile id"))
        })?;
        body.user_profile_id = Some(id.to_owned());
    }
    if profiles.next().is_some() {
        return Err(ApiError::invalid_request(format!("{USER_PROFILE}: header must be sent once")).into());
    }
    Ok(Json(svc.create(&ctx, body).await?).into_response())
}

#[tracing::instrument(skip_all, name = "sessions.routes::list", err(Debug, level = "debug"))]
async fn list(
    Extension(svc): Extension<Arc<SessionsService>>,
    Extension(ctx): Extension<AuthContext>,
    query: ListQuery,
) -> Result<Response, RouteError> {
    let params = query.map();
    let page = LIST.parse(&params)?;
    let filter = SessionFilter {
        agent_id: params.get("agent_id").cloned(),
        agent_version: params
            .get("agent_version")
            .map(|v| {
                v.parse::<u64>()
                    .map_err(|_| ApiError::invalid_request("agent_version: Input should be a valid integer"))
            })
            .transpose()?,
        created: CreatedRange::from_query(&params)?,
        deployment_id: params.get("deployment_id").cloned(),
        include_archived: bool_param(&params, "include_archived")?,
        memory_store_id: params.get("memory_store_id").cloned(),
        order: Order::parse(params.get("order").map(String::as_str), Order::Desc)?,
        statuses: query.all("statuses").into_iter().map(status).collect::<Result<_, _>>()?,
    };
    let sessions = svc.list(&ctx, &filter, &page).await?;
    Ok(Json(Page::from_fetched(sessions, &page).with_prev_page(&page)).into_response())
}

fn status(raw: &str) -> Result<SessionStatus, ApiError> {
    serde_json::from_value(serde_json::Value::String(raw.to_owned())).map_err(|_| {
        ApiError::invalid_request(
            "statuses: Input should be 'rescheduling', 'running', 'idle' or 'terminated'",
        )
    })
}

/// Set when the caller is an environment key: its environment's sessions only.
type Worker = Option<Extension<EnvironmentCaller>>;

/// The environment an environment key reaches.
fn environment(worker: &Worker) -> Option<&str> {
    worker.as_ref().map(|Extension(c)| c.queue.as_str())
}

#[tracing::instrument(skip_all, name = "sessions.routes::get_one", err(Debug, level = "debug"))]
async fn get_one(
    Extension(svc): Extension<Arc<SessionsService>>,
    Extension(ctx): Extension<AuthContext>,
    worker: Worker,
    Path(id): Path<String>,
) -> Result<Response, RouteError> {
    Ok(Json(svc.get(&ctx, &id).await?.seen_from(environment(&worker))?).into_response())
}

#[tracing::instrument(skip_all, name = "sessions.routes::update", err(Debug, level = "debug"))]
async fn update(
    Extension(svc): Extension<Arc<SessionsService>>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<UpdateSessionRequest>,
) -> Result<Response, RouteError> {
    Ok(Json(svc.update(&ctx, &id, body).await?).into_response())
}

#[tracing::instrument(skip_all, name = "sessions.routes::archive", err(Debug, level = "debug"))]
async fn archive(
    Extension(svc): Extension<Arc<SessionsService>>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<String>,
) -> Result<Response, RouteError> {
    Ok(Json(svc.archive(&ctx, &id).await?).into_response())
}

#[tracing::instrument(skip_all, name = "sessions.routes::delete", err(Debug, level = "debug"))]
async fn delete(
    Extension(svc): Extension<Arc<SessionsService>>,
    Extension(ctx): Extension<AuthContext>,
    Path(id): Path<String>,
) -> Result<Response, RouteError> {
    let session = svc.delete(&ctx, &id).await?;
    Ok(Json(Deleted::new(session.id.as_str(), "session_deleted")).into_response())
}
