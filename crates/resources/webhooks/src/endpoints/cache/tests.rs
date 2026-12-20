//! What the sender reads: an endpoint fetched once, held until it lapses or changes, and at most so many held.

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

#[tokio::test]
async fn a_forgotten_endpoint_is_read_again_on_its_next_use() {
    let store = Arc::new(Memory::with("a", "org_1", "https://a.example.com/1", &["whsec_c2VjcmV0"]));
    store.add("b", "org_1", "https://b.example.com/1", &["whsec_c2VjcmV0"]);
    let cache = EndpointCache::new(store.clone(), HELD);
    cache.endpoint("a").await.unwrap();
    cache.endpoint("b").await.unwrap();
    store.endpoints.lock()[0].url = "https://a.example.com/2".into();
    store.endpoints.lock()[1].url = "https://b.example.com/2".into();

    cache.forget("a").await;
    assert_eq!(cache.endpoint("a").await.unwrap().unwrap().url, "https://a.example.com/2");
    assert_eq!(
        cache.endpoint("b").await.unwrap().unwrap().url,
        "https://b.example.com/1",
        "only a is let go"
    );

    cache.forget_all();
    assert_eq!(cache.endpoint("b").await.unwrap().unwrap().url, "https://b.example.com/2");
    assert_eq!(*store.fetched.lock(), 4);
}

#[tokio::test]
async fn a_change_while_the_endpoint_is_read_is_not_lost() {
    let store = Arc::new(Memory::with("a", "org_1", "https://a.example.com/1", &["whsec_c2VjcmV0"]));
    let go = Arc::new(tokio::sync::Notify::new());
    *store.paused.lock() = Some(go.clone());
    let cache = EndpointCache::new(store.clone(), HELD);
    let reading = tokio::spawn({
        let cache = cache.clone();
        async move { cache.endpoint("a").await }
    });
    while *store.fetched.lock() == 0 {
        tokio::task::yield_now().await;
    }
    // The read has the old row; the change commits and is heard before the read answers.
    store.endpoints.lock()[0].url = "https://a.example.com/2".into();
    cache.forget("a").await;
    go.notify_one();
    assert_eq!(reading.await.unwrap().unwrap().unwrap().url, "https://a.example.com/2");
    assert_eq!(
        cache.endpoint("a").await.unwrap().unwrap().url,
        "https://a.example.com/2",
        "the new row is held"
    );
    assert_eq!(*store.fetched.lock(), 2);
}

#[test]
fn a_replica_holds_at_most_ten_thousand_endpoints() {
    assert_eq!(CAPACITY, 10_000);
}
