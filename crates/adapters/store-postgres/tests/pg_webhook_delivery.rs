//! Webhook deliveries end to end: endpoints made in Postgres by the service `agentd webhook-endpoints` runs, each
//! delivery row handed to agentd's `WebhookSender` as the change feed hands it, and posted over TLS to
//! `docker/webhook-receiver`, which verifies the signatures. Each way a delivery ends is tried: delivered, delivered
//! on a retry, dropped after its attempts, refused before any byte is sent, and dropped without an attempt.
//! Gated by `AGENTD_PG_TESTS=1` + `DATABASE_URL` and `AGENTD_WEBHOOK_RECEIVER`; how to run: docs/development.md.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use diesel::OptionalExtension;
use diesel::sql_types::{BigInt, Bool, Text};
use diesel_async::RunQueryDsl;
use serde_json::{Value, json};
use shared::Timestamp;
use shared::hash::SecretKeys;
use shared::net::Guard;
use shared::ports::changes::{Change, ChangeOp, NativeChangeHandler};
use shared::ports::secrets::ExposeSecret;
use store_postgres::{PgBackend, PgDeliveryMarks, PgEndpointSecretsStore, PgWebhookEndpointsStore};
use webhooks::{
    EndpointCache, EndpointError, EndpointSecrets, NativeDeliveryMarks, NewSecret, WebhookEndpoints,
    WebhookSender,
};

const KEYS: &str = "k1:000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

/// The receiver's work dir, when these tests are on.
fn receiver() -> Option<String> {
    let on = std::env::var("AGENTD_PG_TESTS").as_deref() == Ok("1");
    on.then(|| std::env::var("AGENTD_WEBHOOK_RECEIVER").ok()).flatten()
}

/// Unique per call, also between tests that run at once.
fn tag() -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{}x{n}", Timestamp::now().as_datetime().timestamp_nanos_opt().unwrap())
}

/// How a delivery row ended, with its attempt count.
#[derive(Debug, PartialEq)]
enum End {
    Delivered(i64),
    Dropped(i64),
    /// The row is gone.
    Gone,
}

#[derive(diesel::QueryableByName)]
struct Row {
    #[diesel(sql_type = Bool)]
    delivered: bool,
    #[diesel(sql_type = Bool)]
    dropped: bool,
    #[diesel(sql_type = BigInt)]
    attempt: i64,
}

/// One organization, its endpoints' services, and a sender, against the receiver in `dir`.
struct Rig {
    dir: String,
    pg: PgBackend,
    endpoints: WebhookEndpoints,
    secrets: EndpointSecrets,
    sender: WebhookSender,
    org: String,
    tag: String,
}

async fn rig(dir: String) -> Rig {
    let pg = PgBackend::connect(&std::env::var("DATABASE_URL").unwrap()).await.unwrap();
    let keys = SecretKeys::parse(KEYS).unwrap();
    let store = Arc::new(PgWebhookEndpointsStore::new(pg.clone(), keys.clone()));
    // Held for less than the first retry waits, so a retry reads the endpoint as it is then.
    let cache = EndpointCache::new(store.clone(), Duration::from_millis(100));
    // The receiver is on loopback, which the guard refuses: its socket is let through, and 9445, where nothing
    // listens. 9444 stays refused.
    let guard = Guard::allowing(vec!["127.0.0.1:9443".parse().unwrap(), "127.0.0.1:9445".parse().unwrap()]);
    let marks = PgDeliveryMarks::new(pg.clone());
    let sender = WebhookSender::new(cache, marks, guard, Duration::from_secs(1));
    let tag = tag();
    let org = format!("org_wd{tag}");
    let mut conn = pg.diesel.write().await.unwrap();
    diesel::sql_query("INSERT INTO organizations (org_id) VALUES ($1)")
        .bind::<Text, _>(&org)
        .execute(&mut *conn)
        .await
        .unwrap();
    drop(conn);
    let secrets = EndpointSecrets::new(Arc::new(PgEndpointSecretsStore::new(pg.clone(), keys)));
    Rig { dir, endpoints: WebhookEndpoints::new(store), secrets, sender, org, tag, pg }
}

impl Rig {
    /// The receiver's `kind` path for this test on `port`.
    fn url(&self, port: u16, kind: &str) -> String {
        format!("https://webhook-receiver.test:{port}/{kind}/{}", self.tag)
    }

    /// An endpoint of the organization posting to `url`, made as the command makes it.
    async fn endpoint(&self, url: &str) -> (String, NewSecret) {
        let (endpoint, secret) = self.endpoints.create(&self.org, url, None).await.unwrap();
        (endpoint.id, secret)
    }

    /// The receiver trusts `secrets`, and only them, for this test.
    fn trust(&self, secrets: &[&NewSecret]) {
        let lines: String = secrets.iter().map(|s| format!("{}\n", s.value.expose_secret())).collect();
        std::fs::write(format!("{}/secrets/{}.txt", self.dir, self.tag), lines).unwrap();
    }

    /// A delivery row to `endpoint` for an event of `org`, as an event's commit writes it.
    async fn queue(&self, endpoint: &str, org: &str) -> (String, Value) {
        let id = format!("whe_wd{}", tag());
        let body = json!({"type": "event", "id": id, "created_at": "2026-12-20T00:00:00.000000Z",
            "data": {"type": "session.status_idle", "id": "sesn_wd", "organization_id": org, "workspace_id": "wrkspc_wd"}})
        .to_string();
        let mut conn = self.pg.diesel.write().await.unwrap();
        diesel::sql_query(
            "INSERT INTO webhook_deliveries (webhook_id, endpoint_key, endpoint_url, body, next_attempt_at)
             VALUES ($1, $2, 'https://webhook-receiver.test/row-copy', $3, now())",
        )
        .bind::<Text, _>(&id)
        .bind::<Text, _>(endpoint)
        .bind::<Text, _>(&body)
        .execute(&mut *conn)
        .await
        .unwrap();
        let row = json!({"webhook_id": id, "endpoint_key": endpoint, "body": body});
        (id, row)
    }

    /// The change feed hands `row` to the sender, which makes the first attempt before it returns.
    async fn hand(&self, row: Value) {
        let change = Change {
            table: "webhook_deliveries".into(),
            op: ChangeOp::Insert,
            position: None,
            before: None,
            after: Some(row),
        };
        self.sender.handle(&change).await.unwrap();
    }

    /// A delivery of an event of `org` to `endpoint`, handed to the sender.
    async fn deliver(&self, endpoint: &str, org: &str) -> String {
        let (id, row) = self.queue(endpoint, org).await;
        self.hand(row).await;
        id
    }

    /// How delivery `id` ended, waiting for its retries (at most 60 s).
    async fn ended(&self, id: &str) -> End {
        for _ in 0..300 {
            let mut conn = self.pg.diesel.write().await.unwrap();
            let row: Option<Row> = diesel::sql_query(
                "SELECT delivered_at IS NOT NULL AS delivered, dropped_at IS NOT NULL AS dropped, attempt
                 FROM webhook_deliveries WHERE webhook_id = $1",
            )
            .bind::<Text, _>(id)
            .get_result(&mut *conn)
            .await
            .optional()
            .unwrap();
            drop(conn);
            match row {
                None => return End::Gone,
                Some(r) if r.delivered => return End::Delivered(r.attempt),
                Some(r) if r.dropped => return End::Dropped(r.attempt),
                Some(_) => tokio::time::sleep(Duration::from_millis(200)).await,
            }
        }
        panic!("delivery {id} did not end within 60 s");
    }

    /// The receiver's lines for this test.
    fn seen(&self) -> Vec<String> {
        let log = std::fs::read_to_string(format!("{}/receiver.log", self.dir)).unwrap_or_default();
        log.lines()
            .filter(|l| l.split_whitespace().nth(1) == Some(self.tag.as_str()))
            .map(str::to_owned)
            .collect()
    }
}

#[tokio::test]
async fn a_signed_delivery_is_verified_by_the_receiver_and_marked_delivered() {
    let Some(dir) = receiver() else { return };
    let r = rig(dir).await;
    let (endpoint, secret) = r.endpoint(&r.url(9443, "hook")).await;
    r.trust(&[&secret]);
    let id = r.deliver(&endpoint, &r.org).await;
    assert_eq!(r.ended(&id).await, End::Delivered(1));
    let seen = r.seen();
    assert_eq!(seen.len(), 1, "{seen:?}");
    let org = format!("org={}", r.org);
    for part in ["PASS", &format!("id={id}"), &org, "signatures=1", "ua=Claude-Platform"] {
        assert!(seen[0].contains(part), "{part} in {}", seen[0]);
    }
}

#[tokio::test]
async fn setup_refuses_plain_http_loopback_internal_addresses_and_non_urls() {
    let Some(dir) = receiver() else { return };
    let r = rig(dir).await;
    let http = r.url(9443, "hook").replace("https://", "http://");
    for url in [
        http.as_str(),
        "https://localhost:9443/hook",
        "https://127.0.0.1:9443/hook",
        "https://[::1]/hook",
        "https://169.254.169.254/latest/meta-data",
        "https://10.0.0.1/hook",
        "webhook-receiver.test/hook",
    ] {
        let made = r.endpoints.create(&r.org, url, None).await;
        assert!(matches!(made, Err(EndpointError::InvalidUrl(_))), "{url} was accepted");
    }
    assert!(r.endpoints.list(&r.org).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_receiver_that_rejects_every_attempt_gets_three_each_signed_afresh_then_the_delivery_drops() {
    let Some(dir) = receiver() else { return };
    let r = rig(dir).await;
    let (endpoint, _) = r.endpoint(&r.url(9443, "hook")).await;
    let id = r.deliver(&endpoint, &r.org).await;
    assert_eq!(r.ended(&id).await, End::Dropped(3));
    let seen = r.seen();
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert!(seen.iter().all(|l| l.starts_with("FAIL") && l.contains(&format!("id={id}"))), "{seen:?}");
    let stamps: HashSet<&str> =
        seen.iter().filter_map(|l| l.split_whitespace().find(|w| w.starts_with("ts="))).collect();
    assert_eq!(stamps.len(), 3, "each attempt is signed at its own time: {seen:?}");
}

#[tokio::test]
async fn a_rejected_first_attempt_is_retried_and_delivered() {
    let Some(dir) = receiver() else { return };
    let r = rig(dir).await;
    let (endpoint, secret) = r.endpoint(&r.url(9443, "hook")).await;
    let id = r.deliver(&endpoint, &r.org).await;
    r.trust(&[&secret]);
    assert_eq!(r.ended(&id).await, End::Delivered(2));
    let seen = r.seen();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(seen[0].starts_with("FAIL") && seen[1].starts_with("PASS"), "{seen:?}");
}

#[tokio::test]
async fn every_secret_signs_so_a_receiver_holding_only_the_newest_accepts() {
    let Some(dir) = receiver() else { return };
    let r = rig(dir).await;
    let (endpoint, _) = r.endpoint(&r.url(9443, "hook")).await;
    let newest = r.secrets.create(&r.org, &endpoint).await.unwrap();
    r.trust(&[&newest]);
    let id = r.deliver(&endpoint, &r.org).await;
    assert_eq!(r.ended(&id).await, End::Delivered(1));
    let seen = r.seen();
    assert!(seen.len() == 1 && seen[0].starts_with("PASS") && seen[0].contains("signatures=2"), "{seen:?}");
}

#[tokio::test]
async fn a_deleted_secret_no_longer_signs() {
    let Some(dir) = receiver() else { return };
    let r = rig(dir).await;
    let (endpoint, first) = r.endpoint(&r.url(9443, "hook")).await;
    r.secrets.create(&r.org, &endpoint).await.unwrap();
    r.secrets.delete(&r.org, &endpoint, &first.id).await.unwrap();
    r.trust(&[&first]);
    let id = r.deliver(&endpoint, &r.org).await;
    assert_eq!(r.ended(&id).await, End::Dropped(3));
    let seen = r.seen();
    assert!(
        seen.len() == 3 && seen.iter().all(|l| l.starts_with("FAIL") && l.contains("signatures=1")),
        "{seen:?}"
    );
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let Some(dir) = receiver() else { return };
    let r = rig(dir).await;
    let (endpoint, secret) = r.endpoint(&r.url(9443, "redirect")).await;
    r.trust(&[&secret]);
    let id = r.deliver(&endpoint, &r.org).await;
    assert_eq!(r.ended(&id).await, End::Dropped(3));
    let seen = r.seen();
    assert!(seen.len() == 3 && seen.iter().all(|l| l.starts_with("REDIRECT")), "{seen:?}");
}

/// Writes a subscriber's lines to memory.
#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Lines {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn a_name_that_resolves_to_an_internal_address_is_refused_at_each_attempt_and_signalled() {
    let Some(dir) = receiver() else { return };
    let lines = Lines::default();
    let writer = lines.clone();
    let subscriber = tracing_subscriber::fmt().with_writer(move || writer.clone()).with_ansi(false).finish();
    let _on = tracing::subscriber::set_default(subscriber);
    let r = rig(dir).await;
    // A name passes setup; the guard checks the address it resolves to at every connection.
    let (endpoint, secret) = r.endpoint(&r.url(9444, "hook")).await;
    r.trust(&[&secret]);
    let id = r.deliver(&endpoint, &r.org).await;
    assert_eq!(r.ended(&id).await, End::Dropped(3));
    assert!(r.seen().is_empty());
    let logged = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
    let refusals =
        logged.lines().filter(|l| l.contains("net: refused an internal address")).collect::<Vec<_>>();
    assert_eq!(refusals.len(), 3, "{logged}");
    let org = format!("organization={}", r.org);
    for part in ["WARN", "path=\"webhook\"", &org, "ip=\"127.0.0.1\"", "api_key=\"none\""] {
        assert!(refusals[0].contains(part), "{part} in {}", refusals[0]);
    }
}

#[tokio::test]
async fn a_receiver_that_is_down_gets_three_attempts_then_the_delivery_drops() {
    let Some(dir) = receiver() else { return };
    let r = rig(dir).await;
    let (endpoint, _) = r.endpoint(&r.url(9445, "hook")).await;
    let id = r.deliver(&endpoint, &r.org).await;
    assert_eq!(r.ended(&id).await, End::Dropped(3));
}

#[tokio::test]
async fn a_receiver_slower_than_the_attempt_timeout_gets_three_attempts_then_the_delivery_drops() {
    let Some(dir) = receiver() else { return };
    let r = rig(dir).await;
    let (endpoint, secret) = r.endpoint(&r.url(9443, "slow")).await;
    r.trust(&[&secret]);
    let id = r.deliver(&endpoint, &r.org).await;
    assert_eq!(r.ended(&id).await, End::Dropped(3));
    let seen = r.seen();
    assert!(seen.len() == 3 && seen.iter().all(|l| l.starts_with("SLOW")), "{seen:?}");
}

#[tokio::test]
async fn a_disabled_endpoint_gets_nothing() {
    let Some(dir) = receiver() else { return };
    let r = rig(dir).await;
    let (endpoint, secret) = r.endpoint(&r.url(9443, "hook")).await;
    r.trust(&[&secret]);
    r.endpoints.set_enabled(&r.org, &endpoint, false).await.unwrap();
    let id = r.deliver(&endpoint, &r.org).await;
    assert_eq!(r.ended(&id).await, End::Dropped(0));
    assert!(r.seen().is_empty());
}

#[tokio::test]
async fn a_deleted_endpoint_gets_nothing_and_its_waiting_delivery_goes_with_it() {
    let Some(dir) = receiver() else { return };
    let r = rig(dir).await;
    let (endpoint, secret) = r.endpoint(&r.url(9443, "hook")).await;
    r.trust(&[&secret]);
    let (id, row) = r.queue(&endpoint, &r.org).await;
    r.endpoints.delete(&r.org, &endpoint).await.unwrap();
    r.hand(row).await;
    assert_eq!(r.ended(&id).await, End::Gone);
    assert!(r.seen().is_empty());
}

#[tokio::test]
async fn an_event_of_another_organization_is_never_sent_to_the_endpoint() {
    let Some(dir) = receiver() else { return };
    let r = rig(dir).await;
    let (endpoint, secret) = r.endpoint(&r.url(9443, "hook")).await;
    r.trust(&[&secret]);
    let id = r.deliver(&endpoint, &format!("org_other{}", r.tag)).await;
    assert_eq!(r.ended(&id).await, End::Dropped(0));
    assert!(r.seen().is_empty());
}

#[tokio::test]
async fn disabling_the_endpoint_between_attempts_stops_its_retries() {
    let Some(dir) = receiver() else { return };
    let r = rig(dir).await;
    let (endpoint, _) = r.endpoint(&r.url(9443, "hook")).await;
    let id = r.deliver(&endpoint, &r.org).await;
    r.endpoints.set_enabled(&r.org, &endpoint, false).await.unwrap();
    assert_eq!(r.ended(&id).await, End::Dropped(1));
    let seen = r.seen();
    assert!(seen.len() == 1 && seen[0].starts_with("FAIL"), "{seen:?}");
}

#[tokio::test]
async fn a_delivery_s_first_end_is_the_one_saved() {
    let Some(dir) = receiver() else { return };
    let r = rig(dir).await;
    let (endpoint, _) = r.endpoint(&r.url(9443, "hook")).await;
    let (id, _) = r.queue(&endpoint, &r.org).await;
    let marks = PgDeliveryMarks::new(r.pg.clone());
    assert!(marks.delivered(&id, &endpoint, 1).await.unwrap(), "its first end");
    assert!(!marks.dropped(&id, &endpoint, 3).await.unwrap(), "it has ended");
    assert!(!marks.delivered(&id, &endpoint, 2).await.unwrap(), "it has ended");
    assert_eq!(r.ended(&id).await, End::Delivered(1));
}
