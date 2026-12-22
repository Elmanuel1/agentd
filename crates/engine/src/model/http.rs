//! One JSON request to a provider reached over plain HTTP.

use serde_json::Value;

use super::error::{ModelError, retry_after};

/// Send `req` and read its JSON answer; a status outside 2xx is the error it
/// maps to.
pub(super) async fn json(req: reqwest::RequestBuilder) -> Result<Value, ModelError> {
    let transport = |e: reqwest::Error| ModelError::retryable("transport", e.to_string());
    let resp = req.send().await.map_err(transport)?;
    let status = resp.status().as_u16();
    let header = resp.headers().get(reqwest::header::RETRY_AFTER);
    let after = header.and_then(|value| value.to_str().ok()).and_then(retry_after);
    let text = resp.text().await.map_err(transport)?;
    if !(200..300).contains(&status) {
        return Err(ModelError::from_status(status, &text, after));
    }
    serde_json::from_str(&text).map_err(|e| ModelError::retryable("parse_error", e.to_string()))
}
