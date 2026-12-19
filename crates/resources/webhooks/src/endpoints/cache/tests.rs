//! What the sender reads between reloads.

use std::sync::Arc;

use super::*;
use crate::endpoints::fakes::Memory;

#[tokio::test]
async fn a_reload_replaces_what_is_held_and_a_new_endpoint_is_fetched_once() {
    let store = Arc::new(Memory::with("a", "org_1", "https://a.example.com/1", &["whsec_c2VjcmV0"]));
    let cache = EndpointCache::new(store.clone());
    cache.reload().await.unwrap();
    store.endpoints.lock()[0].url = "https://a.example.com/2".into();
    let held = cache.endpoint("a").await.unwrap().unwrap();
    assert_eq!(held.url, "https://a.example.com/1", "held until the next reload");
    cache.reload().await.unwrap();
    assert_eq!(cache.endpoint("a").await.unwrap().unwrap().url, "https://a.example.com/2");
    assert_eq!(*store.fetched.lock(), 0);

    store.add("b", "org_1", "https://b.example.com", &["whsec_c2VjcmV0"]);
    assert!(cache.endpoint("b").await.unwrap().is_some(), "made since the last load");
    assert!(cache.endpoint("b").await.unwrap().is_some());
    assert_eq!(*store.fetched.lock(), 1);

    store.endpoints.lock()[0].enabled = false;
    cache.reload().await.unwrap();
    assert!(cache.endpoint("a").await.unwrap().is_none(), "disabled");
}
