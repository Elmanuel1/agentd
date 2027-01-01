//! A delivery's headers, signature and attempts against a local receiver.

use std::sync::atomic::{AtomicUsize, Ordering};

use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use parking_lot::Mutex;
use serde_json::json;

use super::*;
use crate::endpoints::fakes::Memory;
use crate::sign::{SigningSecret, sign};

#[derive(Default)]
struct Marks(Mutex<Vec<(String, i64)>>);

impl Marks {
    fn push(&self, end: &str, id: &str, attempt: i64) -> Result<bool, BackendError> {
        let mut ends = self.0.lock();
        ends.push((format!("{end} {id}"), attempt));
        Ok(ends.len() == 1)
    }
}

impl NativeDeliveryMarks for Marks {
    async fn delivered(&self, id: &str, _: &str, attempt: i64) -> Result<bool, BackendError> {
        self.push("delivered", id, attempt)
    }
    async fn dropped(&self, id: &str, _: &str, attempt: i64) -> Result<bool, BackendError> {
        self.push("dropped", id, attempt)
    }
}

type Seen = (String, Guard, Arc<Mutex<Vec<HeaderMap>>>, Arc<AtomicUsize>);

/// A local receiver answering `code` (with `location`, when given), its URL
/// and a guard that lets its socket alone through.
async fn receiver_at(code: StatusCode, location: Option<String>) -> Seen {
    let got = Arc::new(Mutex::new(Vec::new()));
    let n = Arc::new(AtomicUsize::new(0));
    let (seen, count) = (got.clone(), n.clone());
    let app = axum::Router::new().route(
        "/hook",
        post(move |h: HeaderMap| async move {
            seen.lock().push(h);
            count.fetch_add(1, Ordering::SeqCst);
            let mut reply = HeaderMap::new();
            if let Some(to) = location {
                reply.insert("location", to.parse().unwrap());
            }
            (code, reply)
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.ok() });
    (format!("http://{addr}/hook"), Guard::allowing(vec![addr]), got, n)
}

async fn receiver(code: StatusCode) -> Seen {
    receiver_at(code, None).await
}

/// Waits until `marks` records the delivery's end.
async fn ended(marks: &Marks) {
    for _ in 0..100 {
        if !marks.0.lock().is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

const BODY: &str = r#"{"type":"event","id":"whe_1","data":{"organization_id":"org_1"}}"#;

fn change(url: &str) -> Change {
    Change {
        table: "webhook_deliveries".into(),
        op: ChangeOp::Insert,
        position: None,
        before: None,
        after: Some(json!({"webhook_id": "whe_1", "endpoint_key": "a", "endpoint_url": url, "body": BODY})),
    }
}

/// How long the tests' caches hold an endpoint: longer than any test, unless a test needs it to lapse.
const HELD: Duration = Duration::from_secs(300);

/// Endpoint `a` of org_1 at `url`, signed with `whsec_c2VjcmV0`, not yet fetched.
fn hooks(url: &str) -> Arc<EndpointCache> {
    EndpointCache::new(Arc::new(Memory::with("a", "org_1", url, &["whsec_c2VjcmV0"])), HELD)
}

#[tokio::test]
async fn a_delivery_is_signed_and_sent_with_live_s_headers() {
    let (url, guard, got, _) = receiver(StatusCode::OK).await;
    let marks = Arc::new(Marks::default());
    let sender = WebhookSender::new(hooks(&url), marks.clone(), guard, Duration::from_millis(10));
    sender.handle(&change(&url)).await.unwrap();
    let h = got.lock()[0].clone();
    assert_eq!(h["user-agent"], "Claude-Platform");
    assert_eq!(h["webhook-id"], "whe_1");
    let ts: i64 = h["webhook-timestamp"].to_str().unwrap().parse().unwrap();
    let secret = SigningSecret::parse("whsec_c2VjcmV0").unwrap();
    assert_eq!(h["webhook-signature"].to_str().unwrap(), sign(&secret, "whe_1", ts, BODY));
    assert_eq!(marks.0.lock().as_slice(), [("delivered whe_1".to_owned(), 1)]);
}

#[tokio::test]
async fn a_refused_delivery_gets_three_attempts_with_one_id_then_drops() {
    let (url, guard, got, n) = receiver(StatusCode::UNAUTHORIZED).await;
    let marks = Arc::new(Marks::default());
    let sender = WebhookSender::new(hooks(&url), marks.clone(), guard, Duration::from_millis(10));
    sender.handle(&change(&url)).await.unwrap();
    ended(&marks).await;
    assert_eq!(n.load(Ordering::SeqCst), 3);
    assert!(got.lock().iter().all(|h| h["webhook-id"] == "whe_1"));
    assert_eq!(marks.0.lock().as_slice(), [("dropped whe_1".to_owned(), 3)]);
}

#[tokio::test]
async fn a_delivery_goes_to_the_endpoint_s_url_not_the_row_s_copy() {
    let (url, guard, _, n) = receiver(StatusCode::OK).await;
    let (elsewhere, _, _, other) = receiver(StatusCode::OK).await;
    let marks = Arc::new(Marks::default());
    let sender = WebhookSender::new(hooks(&url), marks.clone(), guard, Duration::from_millis(10));
    sender.handle(&change(&elsewhere)).await.unwrap();
    assert_eq!((n.load(Ordering::SeqCst), other.load(Ordering::SeqCst)), (1, 0));
    assert_eq!(marks.0.lock().as_slice(), [("delivered whe_1".to_owned(), 1)]);
}

#[tokio::test]
async fn an_endpoint_on_an_internal_address_is_never_called() {
    let (url, _, _, n) = receiver(StatusCode::OK).await;
    let marks = Arc::new(Marks::default());
    let sender = WebhookSender::new(hooks(&url), marks.clone(), Guard::default(), Duration::from_millis(10));
    sender.handle(&change(&url)).await.unwrap();
    ended(&marks).await;
    assert_eq!(n.load(Ordering::SeqCst), 0);
    assert_eq!(marks.0.lock().as_slice(), [("dropped whe_1".to_owned(), 3)]);
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let (target, _, _, followed) = receiver(StatusCode::OK).await;
    let (url, guard, _, n) = receiver_at(StatusCode::FOUND, Some(target)).await;
    let marks = Arc::new(Marks::default());
    let sender = WebhookSender::new(hooks(&url), marks.clone(), guard, Duration::from_millis(10));
    sender.handle(&change(&url)).await.unwrap();
    ended(&marks).await;
    assert_eq!((n.load(Ordering::SeqCst), followed.load(Ordering::SeqCst)), (3, 0));
    assert_eq!(marks.0.lock().as_slice(), [("dropped whe_1".to_owned(), 3)]);
}

#[tokio::test]
async fn each_secret_of_the_endpoint_signs_the_delivery() {
    let (url, guard, got, _) = receiver(StatusCode::OK).await;
    let marks = Arc::new(Marks::default());
    let store =
        Memory::with("a", "org_1", &url, &["whsec_c2VjcmV0", "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw"]);
    let sender = WebhookSender::new(
        EndpointCache::new(Arc::new(store), HELD),
        marks.clone(),
        guard,
        Duration::from_millis(10),
    );
    sender.handle(&change(&url)).await.unwrap();
    let h = got.lock()[0].clone();
    let ts: i64 = h["webhook-timestamp"].to_str().unwrap().parse().unwrap();
    let signed: Vec<String> = ["whsec_c2VjcmV0", "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw"]
        .iter()
        .map(|s| sign(&SigningSecret::parse(s).unwrap(), "whe_1", ts, BODY))
        .collect();
    assert_eq!(h["webhook-signature"].to_str().unwrap(), signed.join(" "));
}

#[tokio::test]
async fn a_disabled_or_deleted_endpoint_gets_nothing_and_is_read_once() {
    let (url, guard, _, n) = receiver(StatusCode::OK).await;
    let marks = Arc::new(Marks::default());
    let store = Arc::new(Memory::with("a", "org_1", &url, &["whsec_c2VjcmV0"]));
    store.endpoints.lock()[0].enabled = false;
    let sender = WebhookSender::new(
        EndpointCache::new(store.clone(), HELD),
        marks.clone(),
        guard,
        Duration::from_millis(10),
    );
    sender.handle(&change(&url)).await.unwrap();
    sender.handle(&change(&url)).await.unwrap();
    assert_eq!(n.load(Ordering::SeqCst), 0);
    assert_eq!(marks.0.lock().as_slice(), [("dropped whe_1".to_owned(), 0), ("dropped whe_1".to_owned(), 0)]);
    assert_eq!(*store.fetched.lock(), 1, "a gone endpoint is held as gone until it lapses");
}

#[tokio::test]
async fn an_endpoint_of_another_organization_than_the_event_is_never_called() {
    let (url, guard, _, n) = receiver(StatusCode::OK).await;
    let marks = Arc::new(Marks::default());
    let store = Arc::new(Memory::with("a", "org_2", &url, &["whsec_c2VjcmV0"]));
    let sender =
        WebhookSender::new(EndpointCache::new(store, HELD), marks.clone(), guard, Duration::from_millis(10));
    sender.handle(&change(&url)).await.unwrap();
    assert_eq!(n.load(Ordering::SeqCst), 0);
    assert_eq!(marks.0.lock().as_slice(), [("dropped whe_1".to_owned(), 0)]);
}

#[tokio::test]
async fn a_retry_reads_the_endpoint_again_and_stops_once_it_is_disabled() {
    let (url, guard, _, n) = receiver(StatusCode::UNAUTHORIZED).await;
    let marks = Arc::new(Marks::default());
    let store = Arc::new(Memory::with("a", "org_1", &url, &["whsec_c2VjcmV0"]));
    // Held for less than the first retry waits, so the retry reads the endpoint again.
    let cache = EndpointCache::new(store.clone(), Duration::from_millis(10));
    let sender = WebhookSender::new(cache, marks.clone(), guard, Duration::from_millis(50));
    sender.handle(&change(&url)).await.unwrap();
    store.endpoints.lock()[0].enabled = false;
    ended(&marks).await;
    assert_eq!(n.load(Ordering::SeqCst), 1);
    assert_eq!(marks.0.lock().as_slice(), [("dropped whe_1".to_owned(), 1)]);
}

#[tokio::test]
async fn a_retry_whose_endpoint_cannot_be_read_counts_the_attempt_as_failed_and_still_ends_with_a_mark() {
    let (url, guard, _, n) = receiver(StatusCode::UNAUTHORIZED).await;
    let marks = Arc::new(Marks::default());
    let store = Arc::new(Memory::with("a", "org_1", &url, &["whsec_c2VjcmV0"]));
    // Held for less than the first retry waits, so each retry asks the store, which is down.
    let cache = EndpointCache::new(store.clone(), Duration::from_millis(10));
    let sender = WebhookSender::new(cache, marks.clone(), guard, Duration::from_millis(50));
    sender.handle(&change(&url)).await.unwrap();
    *store.down.lock() = true;
    ended(&marks).await;
    assert_eq!(n.load(Ordering::SeqCst), 1);
    assert_eq!(marks.0.lock().as_slice(), [("dropped whe_1".to_owned(), 3)]);
}
