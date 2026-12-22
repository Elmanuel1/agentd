//! Keeps the ids the OpenAI-compatible provider serves current: `GET
//! /models` under `AGENTD_MODEL_BASE_URL`, read without a key.

use std::collections::HashSet;

use serde_json::Value;
use shared::prices::install_openrouter;

use super::list_reads::{self, Failure, Read};

/// Read the list under `base_url` at start and once a day.
pub fn spawn(base_url: &str) -> tokio::task::JoinHandle<()> {
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    list_reads::spawn("openrouter", url, |read| hold(&read), |_| {})
}

fn hold(read: &Read) -> Result<(), Failure> {
    let ids = ids(&read.list);
    if ids.is_empty() {
        return Err(Failure::new("no_model", "it lists no model"));
    }
    let models = ids.len();
    install_openrouter(ids);
    tracing::info!(
        list = "openrouter", host = %read.host, bytes = read.bytes, models, "models: the model list is read"
    );
    Ok(())
}

fn ids(list: &Value) -> HashSet<String> {
    let models = list.get("data").and_then(Value::as_array).into_iter().flatten();
    models.filter_map(|m| m.get("id")?.as_str().map(str::to_owned)).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn every_listed_id_is_read() {
        let list =
            json!({"data": [{"id": "openai/gpt-6-luna"}, {"id": "openai/gpt-6-luna:free"}, {"name": "x"}]});
        assert_eq!(ids(&list), HashSet::from(["openai/gpt-6-luna".into(), "openai/gpt-6-luna:free".into()]));
        assert!(hold(&Read { list: json!({}), host: "h".into(), bytes: 2 }).is_err());
    }
}
