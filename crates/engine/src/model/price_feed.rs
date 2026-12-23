//! Keeps this replica's copy of LiteLLM's model list current
//! (`AGENTD_MODEL_PRICES_URL`): the Anthropic API's and Bedrock's models,
//! with their prices and Bedrock's limits.

use shared::prices::{Feed, install, reads};

use super::list_reads::{self, Failure, Read};

/// Read the list at `url` at start and once a day, for a deployment whose
/// Bedrock region is `region`. The loop claims no step, and the API holds a
/// budgeted create, until the first read ends.
pub fn spawn(url: String, region: Option<String>) -> tokio::task::JoinHandle<()> {
    reads::started();
    list_reads::spawn("litellm", url, move |read| hold(&read, region.as_deref()), reads::ended)
}

fn hold(read: &Read, region: Option<&str>) -> Result<(), Failure> {
    let feed = Feed::parse(&read.list, region);
    if feed.is_empty() {
        return Err(Failure::new("no_priced_model", "it prices no Anthropic and no Bedrock model"));
    }
    let (anthropic, bedrock) = feed.counts();
    install(feed);
    tracing::info!(
        list = "litellm", host = %read.host, bytes = read.bytes, anthropic, bedrock, "models: the model list is read"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn e9_a_list_with_no_priced_model_keeps_the_one_last_read() {
        test_support::install_prices();
        let read = Read { list: json!({"data": []}), host: "h".into(), bytes: 1 };
        assert!(hold(&read, None).is_err());
        assert!(shared::prices::lists().models.unwrap().bedrock("amazon.nova-pro-v1:0").is_some());
    }
}
