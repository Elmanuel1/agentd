//! A change to an endpoint or its secrets reaches each replica's cache through `NOTIFY`, well before the endpoint
//! would lapse. Gated by `AGENTD_PG_TESTS=1` + `DATABASE_URL`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::Arc;
use std::time::Duration;

use diesel::sql_types::Text;
use diesel_async::RunQueryDsl;
use shared::Timestamp;
use shared::hash::SecretKeys;
use store_postgres::{
    PgBackend, PgEndpointSecretsStore, PgWebhookEndpointsStore, listen_for_endpoint_changes,
};
use webhooks::{EndpointCache, EndpointSecretsStore, NewSecret, WebhookEndpoint, WebhookEndpointsStore};

const KEYS: &str = "k0:101112131415161718191a1b1c1d1e1f000102030405060708090a0b0c0d0e0f";

/// Longer than the test: only a heard change lets an endpoint go.
const HELD: Duration = Duration::from_secs(3600);

fn enabled() -> bool {
    std::env::var("AGENTD_PG_TESTS").as_deref() == Ok("1")
}

/// Ask `cache` for `id` until `done` holds of the answer, for up to 10 s.
async fn until(cache: &EndpointCache, id: &str, done: impl Fn(Option<&webhooks::Endpoint>) -> bool) -> bool {
    for _ in 0..400 {
        if done(cache.endpoint(id).await.unwrap().as_deref()) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

#[tokio::test]
async fn a_disable_a_new_secret_and_a_delete_let_the_cached_endpoint_go_at_once() {
    if !enabled() {
        return;
    }
    let pg = PgBackend::connect(&std::env::var("DATABASE_URL").unwrap()).await.unwrap();
    let keys = SecretKeys::parse(KEYS).unwrap();
    let store = Arc::new(PgWebhookEndpointsStore::new(pg.clone(), keys.clone()));
    let secrets = PgEndpointSecretsStore::new(pg.clone(), keys);
    let cache = EndpointCache::new(store.clone(), HELD);
    let listening = listen_for_endpoint_changes(&pg, cache.clone());

    let t = Timestamp::now().as_datetime().timestamp_nanos_opt().unwrap();
    let (org, id) = (format!("org_n{t}"), format!("whep_n{t}"));
    let mut conn = pg.diesel.write().await.unwrap();
    diesel::sql_query("INSERT INTO organizations (org_id) VALUES ($1)")
        .bind::<Text, _>(&org)
        .execute(&mut *conn)
        .await
        .unwrap();
    drop(conn);
    let endpoint = WebhookEndpoint {
        id: id.clone(),
        organization_id: org.clone(),
        url: "https://hooks.example.com/in".into(),
        enabled: true,
        created_at: Timestamp::now(),
    };
    store.create(&endpoint, &NewSecret::generate()).await.unwrap();
    assert_eq!(cache.endpoint(&id).await.unwrap().unwrap().secrets.len(), 1);

    assert!(secrets.create(&org, &id, &NewSecret::generate(), 5).await.unwrap());
    assert!(until(&cache, &id, |e| e.is_some_and(|e| e.secrets.len() == 2)).await, "a new secret signs");

    store.set_enabled(&org, &id, false).await.unwrap();
    assert!(until(&cache, &id, |e| e.is_none()).await, "a disabled endpoint gets nothing");

    store.set_enabled(&org, &id, true).await.unwrap();
    assert!(until(&cache, &id, |e| e.is_some()).await, "a re-enabled endpoint is sent to again");

    store.delete(&org, &id).await.unwrap();
    assert!(until(&cache, &id, |e| e.is_none()).await, "a deleted endpoint gets nothing");
    listening.abort();
}
