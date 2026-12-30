//! One JSON request to a provider reached over plain HTTP.

use serde_json::Value;

use super::error::{ModelError, causes, retry_after};

/// Send `req` and read its JSON answer; a status outside 2xx is the error it
/// maps to.
#[tracing::instrument(skip_all, name = "engine.model::http::json", err(Debug, level = "debug"))]
pub(super) async fn json(req: reqwest::RequestBuilder) -> Result<Value, ModelError> {
    let transport = |e: reqwest::Error| ModelError::retryable("transport", causes(&e));
    let resp = req.headers(shared::trace::headers()).send().await.map_err(transport)?;
    let status = resp.status().as_u16();
    let header = resp.headers().get(reqwest::header::RETRY_AFTER);
    let after = header.and_then(|value| value.to_str().ok()).and_then(retry_after);
    let text = resp.text().await.map_err(transport)?;
    if !(200..300).contains(&status) {
        return Err(ModelError::from_status(status, &text, after));
    }
    serde_json::from_str(&text).map_err(|e| ModelError::retryable("parse_error", e.to_string()).about(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_refused_connection_says_so() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let error = json(reqwest::Client::new().get(&url)).await.unwrap_err();
        assert_eq!(error.kind, "transport");
        assert!(error.message.to_lowercase().contains("refused"), "{error}");
    }

    #[tokio::test]
    async fn an_answer_that_is_not_json_is_whole_in_the_log_and_not_in_the_message() {
        let app = axum::Router::new().route("/", axum::routing::get(|| async { "<html>busy</html>" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.ok() });
        let error = json(reqwest::Client::new().get(&url)).await.unwrap_err();
        assert_eq!(error.kind, "parse_error");
        assert!(
            error.for_log().ends_with("<html>busy</html>") && !error.to_string().contains("busy"),
            "{error}"
        );
    }
}
