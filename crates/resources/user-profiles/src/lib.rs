//! user-profiles — an application's records of its end users.
//!
//! Organization-scoped, as live serves them: a profile's id works in every
//! workspace of the organization. A session names one, and its model calls
//! carry the id to the provider.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing))]

pub mod routes;
pub mod service;
pub mod store;
pub mod types;

use std::sync::Arc;

use shared::Module;

pub use service::UserProfilesService;
pub use store::{NativeUserProfilesStore, UserProfilesStore};
pub use types::{UserProfile, UserProfileId};

/// The user profiles module: its routes, which live serves with no beta.
pub fn module(service: Arc<UserProfilesService>) -> Module {
    Module::new(routes::router(), service)
}
