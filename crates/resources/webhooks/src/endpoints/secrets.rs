//! An endpoint's signing secrets: one to [`super::MAX_SECRETS`], each adding a signature to every delivery, so a
//! receiver moves to a new secret before the old one is deleted.

mod service;
mod store;
mod types;

pub use service::EndpointSecrets;
pub use store::{EndpointSecretsStore, NativeEndpointSecretsStore};
pub use types::{EndpointSecret, NewSecret, SecretResource};
