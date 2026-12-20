//! What the sender reads: an endpoint fetched once, held until it lapses, and at most so many held.

use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::endpoints::fakes::Memory;

const HELD: Duration = Duration::from_secs(300);

#[tokio::test]
async fn an_endpoint_is_fetched_on_first_use_and_held_until_it_lapses() {
    let store = Arc::new(Memory::with("a", "org_1", "https://a.example.com/1", &["whsec_c2VjcmV0"]));
    let cache = EndpointCache::new(store.clone(), Duration::from_millis(50));
    assert_eq!(*store.fetched.lock(), 0, "nothing is loaded up front");
    assert_eq!(cache.endpoint("a").await.unwrap().unwrap().url, "https://a.example.com/1");
    store.endpoints.lock()[0].url = "https://a.example.com/2".into();
    assert_eq!(cache.endpoint("a").await.unwrap().unwrap().url, "https://a.example.com/1", "held");
    assert_eq!(*store.fetched.lock(), 1);

    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(cache.endpoint("a").await.unwrap().unwrap().url, "https://a.example.com/2", "fetched again");
    assert_eq!(*store.fetched.lock(), 2);
}

#[tokio::test]
async fn a_disabled_or_missing_endpoint_is_held_as_gone() {
    let store = Arc::new(Memory::with("a", "org_1", "https://a.example.com", &["whsec_c2VjcmV0"]));
    store.endpoints.lock()[0].enabled = false;
    let cache = EndpointCache::new(store.clone(), HELD);
    assert!(cache.endpoint("a").await.unwrap().is_none());
    assert!(cache.endpoint("nope").await.unwrap().is_none());
    assert!(cache.endpoint("a").await.unwrap().is_none());
    assert!(cache.endpoint("nope").await.unwrap().is_none());
    assert_eq!(*store.fetched.lock(), 2);
}

#[tokio::test]
async fn a_failed_fetch_is_not_held() {
    let store = Arc::new(Memory::with("a", "org_1", "https://a.example.com", &["whsec_c2VjcmV0"]));
    let cache = EndpointCache::new(store.clone(), HELD);
    *store.down.lock() = true;
    assert!(matches!(cache.endpoint("a").await, Err(StoreError::Backend(_))));
    *store.down.lock() = false;
    assert!(cache.endpoint("a").await.unwrap().is_some(), "the next use fetches again");
    assert_eq!(*store.fetched.lock(), 2);
}

#[tokio::test]
async fn deliveries_that_miss_together_share_one_fetch() {
    let store = Arc::new(Memory::with("a", "org_1", "https://a.example.com", &["whsec_c2VjcmV0"]));
    let cache = EndpointCache::new(store.clone(), HELD);
    let (x, y, z) = tokio::join!(cache.endpoint("a"), cache.endpoint("a"), cache.endpoint("a"));
    assert!(x.unwrap().is_some() && y.unwrap().is_some() && z.unwrap().is_some());
    assert_eq!(*store.fetched.lock(), 1);
}

#[tokio::test]
async fn past_its_capacity_the_cache_lets_endpoints_go() {
    let store = Arc::new(Memory::default());
    for i in 0..20 {
        store.add(&format!("e{i}"), "org_1", "https://a.example.com", &["whsec_c2VjcmV0"]);
    }
    let cache = EndpointCache::with_capacity(store.clone(), HELD, 5);
    for i in 0..20 {
        assert!(cache.endpoint(&format!("e{i}")).await.unwrap().is_some());
    }
    cache.held.run_pending_tasks().await;
    assert!(cache.held.entry_count() <= 5, "{} held", cache.held.entry_count());
}

#[test]
fn a_replica_holds_at_most_ten_thousand_endpoints() {
    assert_eq!(CAPACITY, 10_000);
}
