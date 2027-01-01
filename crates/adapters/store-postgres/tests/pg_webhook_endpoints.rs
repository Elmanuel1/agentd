//! Webhook endpoints and their secrets over live Postgres: secrets sealed under the master keys and opened for the
//! sender, one organization never reaching another's endpoint, a disabled endpoint left out, a delete that removes
//! the endpoint's rows by name, a delivery's first end kept, and a reseal under the first key. Gated by `AGENTD_PG_TESTS=1` + `DATABASE_URL`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use diesel::sql_types::{BigInt, Text};
use diesel_async::RunQueryDsl;
use shared::Timestamp;
use shared::hash::SecretKeys;
use shared::ports::secrets::ExposeSecret;
use store_postgres::{PgBackend, PgDeliveryMarks, PgEndpointSecretsStore, PgWebhookEndpointsStore};
use webhooks::{
    EndpointSecretsStore, NativeDeliveryMarks, NewSecret, SigningSecret, StoreError, WebhookEndpoint,
    WebhookEndpointsStore,
};

const K0: &str = "k0:101112131415161718191a1b1c1d1e1f000102030405060708090a0b0c0d0e0f";
const K1: &str = "k1:000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

fn enabled() -> bool {
    std::env::var("AGENTD_PG_TESTS").as_deref() == Ok("1")
}

async fn backend() -> PgBackend {
    let url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://agentd:agentd@localhost:5432/agentd".into());
    PgBackend::connect(&url).await.unwrap()
}

/// Unique per call, also between tests that run at once.
fn tag() -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{}{n}", Timestamp::now().as_datetime().timestamp_nanos_opt().unwrap())
}

#[derive(diesel::QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

async fn count(pg: &PgBackend, sql: &str, a: &str) -> i64 {
    let mut conn = pg.diesel.get().await.unwrap();
    let row: Count = diesel::sql_query(sql).bind::<Text, _>(a).get_result(&mut *conn).await.unwrap();
    row.n
}

/// A new organization, and an endpoint of it with its first secret.
async fn made(pg: &PgBackend, store: &PgWebhookEndpointsStore) -> (WebhookEndpoint, NewSecret) {
    let t = tag();
    let mut conn = pg.diesel.write().await.unwrap();
    diesel::sql_query("INSERT INTO organizations (org_id) VALUES ($1)")
        .bind::<Text, _>(format!("org_w{t}"))
        .execute(&mut *conn)
        .await
        .unwrap();
    let endpoint = WebhookEndpoint {
        id: format!("whep_{t}"),
        organization_id: format!("org_w{t}"),
        url: "https://hooks.example.com/in".into(),
        enabled: true,
        created_at: Timestamp::now(),
    };
    let secret = NewSecret::generate();
    store.create(&endpoint, &secret).await.unwrap();
    (endpoint, secret)
}

/// A delivery `whe_<id>` waiting for endpoint `id`.
async fn queue(pg: &PgBackend, id: &str) {
    let mut conn = pg.diesel.write().await.unwrap();
    diesel::sql_query(
        "INSERT INTO webhook_deliveries (webhook_id, endpoint_key, endpoint_url, body, next_attempt_at) \
         VALUES ('whe_' || $1, $1, 'https://hooks.example.com/in', '{}', now())",
    )
    .bind::<Text, _>(id)
    .execute(&mut *conn)
    .await
    .unwrap();
}

fn signing(secret: &NewSecret) -> SigningSecret {
    SigningSecret::parse(secret.value.expose_secret()).unwrap()
}

#[tokio::test]
async fn each_secret_is_sealed_and_opened_for_the_sender_and_only_its_organization_reaches_it() {
    if !enabled() {
        return;
    }
    let pg = backend().await;
    let keys = SecretKeys::parse(K1).unwrap();
    let store = PgWebhookEndpointsStore::new(pg.clone(), keys.clone());
    let secrets = PgEndpointSecretsStore::new(pg.clone(), keys);
    let (endpoint, first) = made(&pg, &store).await;
    let (org, id) = (endpoint.organization_id.as_str(), endpoint.id.as_str());
    assert!(matches!(store.create(&endpoint, &NewSecret::generate()).await, Err(StoreError::Exists(_))));
    let second = NewSecret::generate();
    assert!(secrets.create(org, id, &second, 5).await.unwrap());
    assert!(
        !secrets.create(org, id, &NewSecret::generate(), 2).await.unwrap(),
        "an endpoint at its most takes no other"
    );

    let stored =
        count(&pg, "SELECT count(*) AS n FROM webhook_endpoint_secrets WHERE endpoint_id = $1", id).await;
    assert_eq!(stored, 2);
    let plain = count(
        &pg,
        "SELECT count(*) AS n FROM webhook_endpoint_secrets s WHERE s.endpoint_id = $1 \
         AND position(convert_to('whsec_', 'UTF8') in s.sealed_value) > 0",
        id,
    )
    .await;
    assert_eq!(plain, 0, "no value is stored in the clear");

    let sending = store.sending_one(id).await.unwrap().unwrap();
    assert_eq!(
        (sending.organization_id.as_str(), sending.url.as_str()),
        (org, "https://hooks.example.com/in")
    );
    assert_eq!(sending.secrets, vec![signing(&first), signing(&second)]);
    assert_eq!(
        secrets.list(org, id).await.unwrap().iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
        [first.id.clone(), second.id.clone()]
    );

    assert!(matches!(store.get("org_other", id).await, Err(StoreError::NotFound(_))));
    assert!(matches!(store.set_enabled("org_other", id, false).await, Err(StoreError::NotFound(_))));
    assert!(matches!(store.delete("org_other", id).await, Err(StoreError::NotFound(_))));
    let other = secrets.create("org_other", id, &NewSecret::generate(), 5).await;
    assert!(matches!(other, Err(StoreError::NotFound(_))));
    assert!(matches!(secrets.list("org_other", id).await, Err(StoreError::NotFound(_))));
    assert!(matches!(secrets.delete("org_other", id, &first.id, 1).await, Err(StoreError::NotFound(_))));
    assert_eq!(store.list(org).await.unwrap(), vec![endpoint.clone()]);

    store.set_enabled(org, id, false).await.unwrap();
    assert!(store.sending_one(id).await.unwrap().is_none(), "a disabled endpoint gets nothing");
    assert!(!store.get(org, id).await.unwrap().enabled);
}

#[tokio::test]
async fn a_delete_removes_the_endpoint_its_secrets_and_its_deliveries_by_name() {
    if !enabled() {
        return;
    }
    let pg = backend().await;
    let store = PgWebhookEndpointsStore::new(pg.clone(), SecretKeys::parse(K1).unwrap());
    let (endpoint, _) = made(&pg, &store).await;
    let id = endpoint.id.as_str();
    queue(&pg, id).await;
    store.delete(&endpoint.organization_id, id).await.unwrap();
    for table in ["webhook_deliveries WHERE endpoint_key", "webhook_endpoint_secrets WHERE endpoint_id"] {
        assert_eq!(count(&pg, &format!("SELECT count(*) AS n FROM {table} = $1"), id).await, 0, "{table}");
    }
    assert_eq!(count(&pg, "SELECT count(*) AS n FROM webhook_endpoints WHERE endpoint_id = $1", id).await, 0);
    assert!(matches!(store.delete(&endpoint.organization_id, id).await, Err(StoreError::NotFound(_))));
}

#[tokio::test]
async fn a_delivery_s_first_end_is_the_one_saved() {
    if !enabled() {
        return;
    }
    let pg = backend().await;
    let store = PgWebhookEndpointsStore::new(pg.clone(), SecretKeys::parse(K1).unwrap());
    let (endpoint, _) = made(&pg, &store).await;
    let id = endpoint.id.as_str();
    queue(&pg, id).await;
    let (delivery, marks) = (format!("whe_{id}"), PgDeliveryMarks::new(pg.clone()));
    assert!(marks.delivered(&delivery, id, 1).await.unwrap(), "its first end");
    assert!(!marks.dropped(&delivery, id, 3).await.unwrap(), "it has ended");
    assert!(!marks.delivered(&delivery, id, 2).await.unwrap(), "it has ended");
    let first = "SELECT count(*) AS n FROM webhook_deliveries WHERE endpoint_key = $1 \
                 AND delivered_at IS NOT NULL AND dropped_at IS NULL AND attempt = 1";
    assert_eq!(count(&pg, first, id).await, 1);
}

#[tokio::test]
async fn an_organization_has_one_endpoint_per_url_until_it_is_deleted() {
    if !enabled() {
        return;
    }
    let pg = backend().await;
    let store = PgWebhookEndpointsStore::new(pg.clone(), SecretKeys::parse(K1).unwrap());
    let (endpoint, _) = made(&pg, &store).await;
    let second = WebhookEndpoint { id: format!("{}_2", endpoint.id), ..endpoint.clone() };
    let refused = store.create(&second, &NewSecret::generate()).await;
    assert!(
        matches!(&refused, Err(StoreError::Exists(named)) if named.contains(&endpoint.id)),
        "the second endpoint for the URL names the first: {refused:?}"
    );
    let ours = "SELECT count(*) AS n FROM webhook_endpoints WHERE org_id = $1";
    assert_eq!(count(&pg, ours, &endpoint.organization_id).await, 1, "the refused endpoint left no row");

    store.delete(&endpoint.organization_id, &endpoint.id).await.unwrap();
    store.create(&second, &NewSecret::generate()).await.unwrap();
    assert_eq!(
        count(&pg, ours, &endpoint.organization_id).await,
        1,
        "after a delete the URL can be added again"
    );
}

#[tokio::test]
async fn a_reseal_moves_every_secret_to_the_first_key_and_names_any_that_does_not_open() {
    if !enabled() {
        return;
    }
    let pg = backend().await;
    let old = PgWebhookEndpointsStore::new(pg.clone(), SecretKeys::parse(K0).unwrap());
    let (endpoint, secret) = made(&pg, &old).await;
    let id = endpoint.id.as_str();
    let both = PgWebhookEndpointsStore::new(pg.clone(), SecretKeys::parse(&format!("{K1},{K0}")).unwrap());
    let resealed = both.reseal().await.unwrap();
    assert!(resealed.moved >= 1);
    assert!(!resealed.remaining.iter().any(|(row, _)| row.starts_with(id)), "{:?}", resealed.remaining);
    let k1 = count(
        &pg,
        "SELECT count(*) AS n FROM webhook_endpoint_secrets WHERE endpoint_id = $1 AND key_id = 'k1'",
        id,
    )
    .await;
    assert_eq!(k1, 1);
    let new_only = PgWebhookEndpointsStore::new(pg.clone(), SecretKeys::parse(K1).unwrap());
    assert_eq!(new_only.sending_one(id).await.unwrap().unwrap().secrets, vec![signing(&secret)]);
}

#[tokio::test]
async fn two_deletes_of_an_endpoint_s_two_secrets_at_once_leave_one() {
    if !enabled() {
        return;
    }
    let pg = backend().await;
    let keys = SecretKeys::parse(K1).unwrap();
    let store = PgWebhookEndpointsStore::new(pg.clone(), keys.clone());
    let secrets = PgEndpointSecretsStore::new(pg.clone(), keys);
    let (endpoint, first) = made(&pg, &store).await;
    let (org, id) = (endpoint.organization_id.as_str(), endpoint.id.as_str());
    let second = NewSecret::generate();
    assert!(secrets.create(org, id, &second, 5).await.unwrap());

    let (a, b) = tokio::join!(secrets.delete(org, id, &first.id, 1), secrets.delete(org, id, &second.id, 1));
    let mut deleted = [a.unwrap(), b.unwrap()];
    deleted.sort();
    assert_eq!(deleted, [false, true], "the endpoint's lock lets only one of them go");
    assert_eq!(secrets.list(org, id).await.unwrap().len(), 1);
}
