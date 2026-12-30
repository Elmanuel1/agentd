//! The change feed agentd reads: Kafka when `AGENTD_KAFKA_BROKERS` is set,
//! else Valkey Streams.

use std::sync::Arc;

use aws_common::MskAuthToken;
use changes_kafka::{KafkaChanges, KafkaClient};
use opentelemetry::metrics::Meter;
use sessions::live::LiveStreams;
use sessions::live_feed::{LiveEnds, LiveEvents};
use shared::ports::SchedulerPort;
use shared::ports::changes::{ChangeHandler, Source};
use shared::ports::fire::FireRegistry;
use signals_valkey::{Valkey, ValkeyChanges};
use store_postgres::{PgBackend, PgDeliveryMarks, PgWebhookEndpointsStore, ScheduleOutbox};
use tokio::task::JoinHandle;
use webhooks::{EndpointCache, WebhookSender};

use super::BootError;
use crate::config::{KafkaAuth, StreamsConfig, WebhooksConfig};
use crate::telemetry;

/// The spacing of a webhook's attempts: live retries about 31 s apart (H-3).
const WEBHOOK_RETRY: std::time::Duration = std::time::Duration::from_secs(31);

/// Start the feed `streams` selects, its handlers the schedule outbox (applying to
/// `schedules`), the webhook sender when `hooks` has keys to open endpoint secrets
/// with, and the appends to `live`, with its slot's lag measured on `meter`.
#[tracing::instrument(skip_all, name = "api.backends::feed::start", err(Debug, level = "debug"))]
pub(crate) async fn start(
    streams: &StreamsConfig,
    valkey: &Valkey,
    pg: &PgBackend,
    schedules: Arc<dyn SchedulerPort>,
    hooks: &WebhooksConfig,
    live: Arc<dyn LiveStreams>,
    meter: &Meter,
) -> Result<ChangeFeed, BootError> {
    let feed = ChangeFeed::from_config(streams, valkey).await;
    drop(telemetry::feed::watch(meter, pg.diesel.clone(), &streams.changes_slot));
    let mut handlers: Vec<Arc<dyn ChangeHandler>> = vec![
        Arc::new(ScheduleOutbox::new(schedules)),
        Arc::new(LiveEvents(live.clone())),
        Arc::new(LiveEnds(live)),
    ];
    match &hooks.keys {
        Some(keys) => {
            let store = Arc::new(PgWebhookEndpointsStore::new(pg.clone(), keys.clone()));
            let endpoints = EndpointCache::new(store, hooks.cache_ttl);
            drop(store_postgres::listen_for_endpoint_changes(pg, endpoints.clone()));
            let marks = PgDeliveryMarks::new(pg.clone());
            let guard = shared::net::Guard::default();
            handlers.push(Arc::new(WebhookSender::new(endpoints, marks, guard, WEBHOOK_RETRY)));
        }
        None => tracing::info!("webhooks: AGENTD_SECRET_KEYS is unset, so no webhook is sent"),
    }
    let read: Vec<Source> = handlers.iter().map(|h| h.source()).collect();
    drop(feed.spawn(handlers));
    feed.trim_unread(&unread(store_postgres::tracked_tables(pg).await?, &read));
    Ok(feed)
}

/// The tables of `tracked` no handler reads: a stream a handler reads is trimmed by its reader.
fn unread(tracked: Vec<String>, read: &[Source]) -> Vec<String> {
    tracked.into_iter().filter(|t| !read.contains(&Source::Table(t.clone()))).collect()
}

/// Where the table changes and an external scheduler's fires arrive.
#[derive(Debug, Clone)]
pub enum ChangeFeed {
    /// Valkey Streams, read by this replica as its own consumer.
    Valkey(ValkeyChanges),
    /// Kafka topics.
    Kafka(KafkaChanges),
}

impl ChangeFeed {
    /// The feed `streams` selects; Valkey Streams on `valkey` without Kafka.
    #[tracing::instrument(skip_all, name = "api.backends::feed::from_config")]
    pub(crate) async fn from_config(streams: &StreamsConfig, valkey: &Valkey) -> Self {
        let prefix = &streams.changes_prefix;
        match &streams.kafka_brokers {
            Some(brokers) => {
                let client = KafkaClient::new(streams.kafka.properties.clone());
                let client = match streams.kafka.auth {
                    KafkaAuth::Password => client,
                    KafkaAuth::AwsIam => client
                        .with_bearer(Arc::new(MskAuthToken::new(aws_common::sdk_config(None, None).await))),
                };
                Self::Kafka(KafkaChanges::new(brokers, prefix).with_client(client))
            }
            None => {
                let consumer = format!("agentd-{}", uuid::Uuid::new_v4());
                Self::Valkey(ValkeyChanges::new(valkey, prefix, &consumer))
            }
        }
    }

    /// Read each handler's table on a task of its own.
    pub(crate) fn spawn(&self, handlers: Vec<Arc<dyn ChangeHandler>>) -> Vec<JoinHandle<()>> {
        match self {
            Self::Valkey(feed) => feed.spawn(handlers),
            Self::Kafka(feed) => feed.spawn(handlers),
        }
    }

    /// Keep the streams of `tables`, which no agentd handler reads, from growing without bound,
    /// one trim per stream; Kafka's topics keep their own retention.
    pub(crate) fn trim_unread(&self, tables: &[String]) {
        match self {
            Self::Valkey(feed) => feed.trim_unread(tables),
            Self::Kafka(_) => {}
        }
    }

    /// Run an external scheduler's fires.
    pub(crate) fn spawn_fires(&self, fires: Arc<FireRegistry>) -> JoinHandle<()> {
        match self {
            Self::Valkey(feed) => feed.spawn_fires(fires),
            Self::Kafka(feed) => feed.spawn_fires(fires),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tracked_table_a_handler_reads_is_left_to_its_reader() {
        let tracked = ["sessions", "session_events", "agents"].map(String::from).to_vec();
        let read =
            [Source::Table("sessions".into()), Source::Table("session_events".into()), Source::Messages];
        assert_eq!(unread(tracked, &read), vec!["agents".to_owned()]);
    }
}
