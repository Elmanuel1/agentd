//! A secret as it is listed, and as it is made: its value exists outside its sealed row only at creation.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rand::Rng;
use shared::ports::secrets::{SecretString, into_secret};
use shared::{Id, Resource, Timestamp};

/// Marker for generated `whsk_…` ids.
#[derive(Debug, Clone, Copy)]
pub struct SecretResource;
impl Resource for SecretResource {
    const PREFIX: &'static str = "whsk";
    const LABEL: &'static str = "webhook endpoint secret";
}

/// One secret as it is listed: never its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointSecret {
    /// Its id.
    pub id: String,
    /// The endpoint it signs for.
    pub endpoint_id: String,
    /// When it was made.
    pub created_at: Timestamp,
}

/// A secret just made: its id and its `whsec_` value, shown once.
#[derive(Debug, Clone)]
pub struct NewSecret {
    /// Its id.
    pub id: String,
    /// `whsec_` and the base64 of 32 random bytes.
    pub value: SecretString,
}

impl NewSecret {
    /// A fresh secret.
    pub fn generate() -> Self {
        let mut raw = [0u8; 32];
        rand::rng().fill_bytes(&mut raw);
        let value = into_secret(format!("whsec_{}", STANDARD.encode(raw)));
        zeroize::Zeroize::zeroize(&mut raw);
        Self { id: Id::<SecretResource>::generate().as_str().to_owned(), value }
    }
}
