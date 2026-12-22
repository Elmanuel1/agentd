//! Reads a public model list at start and once a day, for as long as the
//! process runs. A read that fails keeps the list last read and is tried again
//! after a minute, doubling to an hour until one succeeds.

use std::time::Duration;

use serde_json::Value;

use crate::list_metrics;

/// How often a list is read again.
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// The wait after a first failed read, and the longest after more.
const FIRST_RETRY: Duration = Duration::from_secs(60);
const LAST_RETRY: Duration = Duration::from_secs(60 * 60);
/// How long one read may take.
const TIMEOUT: Duration = Duration::from_secs(30);
/// The largest list read; LiteLLM's is about 6 MB.
const MAX_BYTES: usize = 16 << 20;

/// A list as its URL served it.
#[derive(Debug)]
pub struct Read {
    /// The list.
    pub list: Value,
    /// The host that served it.
    pub host: String,
    /// Its size.
    pub bytes: usize,
}

/// Why a read gave no list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    kind: &'static str,
    detail: String,
}

impl Failure {
    /// A failure of this `kind`, for the log line that reports it.
    pub fn new(kind: &'static str, detail: impl Into<String>) -> Self {
        Self { kind, detail: detail.into() }
    }
}

/// Read the list `name` at `url` now and on its schedule, giving each to
/// `install`, which refuses one it cannot use; `ended` hears of each read's
/// end and the wait until the next.
pub(super) fn spawn(
    name: &'static str,
    url: String,
    install: impl Fn(Read) -> Result<(), Failure> + Send + 'static,
    ended: fn(Duration),
) -> tokio::task::JoinHandle<()> {
    list_metrics::follow(name);
    tokio::spawn(async move {
        let http = reqwest::Client::builder().timeout(TIMEOUT).build().unwrap_or_default();
        let mut failures = 0;
        loop {
            let outcome = read(&http, &url).await.and_then(&install);
            list_metrics::read(name, outcome.is_ok());
            let next = match &outcome {
                Ok(()) => EVERY,
                Err(_) => retry_in(failures),
            };
            failures = match outcome {
                Ok(()) => 0,
                Err(e) => {
                    let at = (chrono::Utc::now() + next).to_rfc3339();
                    tracing::warn!(
                        list = name, url = %url, kind = e.kind, error = %e.detail, next_read = %at,
                        "models: a model list cannot be read; the list last read stays"
                    );
                    failures + 1
                }
            };
            ended(next);
            tokio::time::sleep(next).await;
        }
    })
}

/// The wait after `failures` earlier failed reads in a row and one more.
fn retry_in(failures: u32) -> Duration {
    FIRST_RETRY.saturating_mul(2_u32.saturating_pow(failures)).min(LAST_RETRY)
}

async fn read(http: &reqwest::Client, url: &str) -> Result<Read, Failure> {
    let transport = |e: reqwest::Error| {
        let kind = if e.is_timeout() { "timeout" } else { "transport" };
        Failure::new(kind, e.without_url().to_string())
    };
    let mut resp = http.get(url).send().await.map_err(transport)?;
    if !resp.status().is_success() {
        return Err(Failure::new("status", format!("HTTP {}", resp.status().as_u16())));
    }
    let host = resp.url().host_str().unwrap_or_default().to_owned();
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(transport)? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_BYTES {
            return Err(Failure::new("too_large", format!("the list is over {MAX_BYTES} bytes")));
        }
    }
    let list = serde_json::from_slice(&body).map_err(|e| Failure::new("not_json", e.to_string()))?;
    Ok(Read { list, host, bytes: body.len() })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::Router;
    use axum::http::StatusCode;
    use axum::routing::get;
    use parking_lot::Mutex;
    use serde_json::json;

    use super::*;

    #[test]
    fn e8_e14_a_failed_read_is_tried_again_after_a_minute_doubling_to_an_hour() {
        let waits: Vec<u64> = (0..8).map(|n| retry_in(n).as_secs() / 60).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60]);
        assert_eq!(retry_in(u32::MAX), LAST_RETRY);
    }

    /// Keeps the log lines written to it.
    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn e22_a_failed_read_warns_with_its_kind_and_the_next_read() {
        let app = Router::new().route("/", get(|| async { StatusCode::SERVICE_UNAVAILABLE }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.ok() });
        let lines = Lines::default();
        let writer = lines.clone();
        let subscriber = tracing_subscriber::fmt().json().with_writer(move || writer.clone()).finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        let reads = spawn("e22", url, |_| Ok(()), |_| {});
        let line = async {
            loop {
                let text = String::from_utf8(lines.0.lock().clone()).unwrap();
                if let Some(line) = text.lines().find(|l| l.contains("a model list cannot be read")) {
                    return serde_json::from_str::<Value>(line).unwrap();
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let line = tokio::time::timeout(Duration::from_secs(10), line).await.unwrap();
        reads.abort();
        assert_eq!((&line["level"], &line["fields"]["kind"]), (&json!("WARN"), &json!("status")));
        assert!(line["fields"]["next_read"].as_str().unwrap().contains('T'));
    }

    #[tokio::test]
    async fn e9_a_list_that_is_refused_too_large_or_no_json_is_a_failure() {
        let app = Router::new()
            .route("/ok", get(|| async { "{\"a\": 1}" }))
            .route("/down", get(|| async { StatusCode::SERVICE_UNAVAILABLE }))
            .route("/large", get(|| async { " ".repeat(MAX_BYTES + 1) }))
            .route("/html", get(|| async { "<html>" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.ok() });
        let http = reqwest::Client::new();
        let kind = async |path: &str| read(&http, &format!("{base}{path}")).await.map_err(|e| e.kind);
        let ok = kind("/ok").await.unwrap();
        assert_eq!((ok.host.as_str(), ok.bytes), ("127.0.0.1", 8));
        assert_eq!(kind("/down").await.unwrap_err(), "status");
        assert_eq!(kind("/large").await.unwrap_err(), "too_large");
        assert_eq!(kind("/html").await.unwrap_err(), "not_json");
    }
}
