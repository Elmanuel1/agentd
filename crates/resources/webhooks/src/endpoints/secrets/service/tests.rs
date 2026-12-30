//! One to five secrets per endpoint, each operation only through the endpoint's organization.

use std::sync::Arc;

use super::*;
use crate::endpoints::fakes::Memory;
use crate::endpoints::service::WebhookEndpoints;
use crate::endpoints::store::StoreError;

async fn one_endpoint() -> (EndpointSecrets, String, String) {
    let store = Arc::new(Memory::default());
    let endpoints = WebhookEndpoints::new(store.clone());
    let (made, first) = endpoints.create("org_1", "https://hooks.example.com/x", None).await.unwrap();
    (EndpointSecrets::new(store), made.id, first.id)
}

#[tokio::test]
async fn an_endpoint_takes_secrets_up_to_five() {
    let (secrets, endpoint, _) = one_endpoint().await;
    for _ in 1..MAX_SECRETS {
        secrets.create("org_1", &endpoint).await.unwrap();
    }
    assert_eq!(secrets.list("org_1", &endpoint).await.unwrap().len(), MAX_SECRETS);
    assert!(matches!(secrets.create("org_1", &endpoint).await, Err(EndpointError::TooManySecrets)));
}

#[tokio::test]
async fn the_last_secret_stays_and_another_secret_goes() {
    let (secrets, endpoint, first) = one_endpoint().await;
    assert!(matches!(secrets.delete("org_1", &endpoint, &first).await, Err(EndpointError::LastSecret)));
    let second = secrets.create("org_1", &endpoint).await.unwrap();
    secrets.delete("org_1", &endpoint, &first).await.unwrap();
    let left: Vec<String> =
        secrets.list("org_1", &endpoint).await.unwrap().into_iter().map(|s| s.id).collect();
    assert_eq!(left, [second.id]);
    let unknown = secrets.delete("org_1", &endpoint, "whsk_nope").await;
    assert!(matches!(unknown, Err(EndpointError::Store(StoreError::NotFound(_)))));
}

#[tokio::test]
async fn another_organization_never_reaches_an_endpoint_s_secrets() {
    let (secrets, endpoint, first) = one_endpoint().await;
    let not_found =
        |r: &Result<_, EndpointError>| matches!(r, Err(EndpointError::Store(StoreError::NotFound(_))));
    assert!(not_found(&secrets.create("org_2", &endpoint).await.map(drop)));
    assert!(not_found(&secrets.list("org_2", &endpoint).await.map(drop)));
    assert!(not_found(&secrets.delete("org_2", &endpoint, &first).await));
    assert_eq!(secrets.list("org_1", &endpoint).await.unwrap().len(), 1);
}
