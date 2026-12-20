//! Where an endpoint may point, and that only its organization reaches it.

use std::sync::Arc;

use shared::ports::secrets::ExposeSecret;

use super::*;
use crate::endpoints::fakes::Memory;
use crate::endpoints::store::StoreError;

fn service() -> (WebhookEndpoints, Arc<Memory>) {
    let store = Arc::new(Memory::default());
    (WebhookEndpoints::new(store.clone()), store)
}

#[tokio::test]
async fn a_created_endpoint_has_a_generated_id_and_one_whsec_secret() {
    let (endpoints, store) = service();
    let (made, secret) = endpoints.create("org_1", "https://hooks.example.com/x", None).await.unwrap();
    assert!(made.id.starts_with("whep_"), "{}", made.id);
    assert!((made.enabled, made.organization_id.as_str()) == (true, "org_1"));
    assert!(secret.id.starts_with("whsk_") && secret.value.expose_secret().starts_with("whsec_"));
    assert!(crate::sign::SigningSecret::parse(secret.value.expose_secret()).is_some());
    assert_eq!(store.secrets.lock().len(), 1);
    let (named, _) = endpoints.create("org_1", "https://hooks.example.com/y", Some("hook_1")).await.unwrap();
    assert_eq!(named.id, "hook_1");
    let again = endpoints.create("org_1", "https://hooks.example.com/y", Some("hook_1")).await;
    assert!(matches!(again, Err(EndpointError::Store(StoreError::Exists(_)))));
    let same_url = endpoints.create("org_1", "https://hooks.example.com/y", None).await;
    assert!(matches!(same_url, Err(EndpointError::Store(StoreError::Exists(id))) if id == "hook_1"));
    let other_org = endpoints.create("org_2", "https://hooks.example.com/y", None).await;
    assert!(other_org.is_ok(), "another organization may post to the same URL");
    let bad = endpoints.create("org_1", "https://hooks.example.com/y", Some("a/b")).await;
    assert!(matches!(bad, Err(EndpointError::InvalidId(_))));
}

#[tokio::test]
async fn an_endpoint_must_be_https_and_not_an_internal_address() {
    let (endpoints, store) = service();
    for url in [
        "http://hooks.example.com/x",
        "not a url",
        "https://localhost/x",
        "https://api.localhost/x",
        "https://127.0.0.1/x",
        "https://10.0.0.5/x",
        "https://169.254.169.254/latest",
        "https://[::1]/x",
        "https://[fd00::1]/x",
    ] {
        let refused = endpoints.create("org_1", url, None).await;
        assert!(matches!(refused, Err(EndpointError::InvalidUrl(_))), "{url}");
    }
    assert!(store.endpoints.lock().is_empty());
    assert!(endpoints.create("org_1", "https://203.0.113.9:8443/x", None).await.is_ok());
}

#[tokio::test]
async fn another_organization_never_reaches_an_endpoint() {
    let (endpoints, _) = service();
    let (made, _) = endpoints.create("org_1", "https://hooks.example.com/x", None).await.unwrap();
    let not_found =
        |r: Result<(), EndpointError>| matches!(r, Err(EndpointError::Store(StoreError::NotFound(_))));
    assert!(endpoints.list("org_2").await.unwrap().is_empty());
    assert!(matches!(
        endpoints.get("org_2", &made.id).await,
        Err(EndpointError::Store(StoreError::NotFound(_)))
    ));
    assert!(not_found(endpoints.set_enabled("org_2", &made.id, false).await));
    assert!(not_found(endpoints.delete("org_2", &made.id).await));
    endpoints.set_enabled("org_1", &made.id, false).await.unwrap();
    assert!(!endpoints.get("org_1", &made.id).await.unwrap().enabled);
    endpoints.delete("org_1", &made.id).await.unwrap();
    assert!(endpoints.list("org_1").await.unwrap().is_empty());
}
