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
use store_postgres::{PgBackend, PgDeliveryMarks, ScheduleOutbox};
use tokio::task::JoinHandle;
use webhooks::{WebhookSender, Webhooks};

use super::BootError;
use crate::config::{KafkaAuth, StreamsConfig};
use crate::telemetry;

/// The spacing of a webhook's attempts: live retries about 31 s apart (H-3).
const WEBHOOK_RETRY: std::time::Duration = std::time::Duration::from_secs(31);

/// Start the feed `streams` selects, its handlers the schedule outbox (applying to
/// `schedules`), the webhook sender for `hooks` and the appends to `live`, with its
/// slot's lag measured on `meter`.
pub(crate) async fn start(
    streams: &StreamsConfig,
    valkey: &Valkey,
    pg: &PgBackend,
    schedules: Arc<dyn SchedulerPort>,
    hooks: Arc<Webhooks>,
    live: Arc<dyn LiveStreams>,
    meter: &Meter,
) -> Result<ChangeFeed, BootError> {
    let feed = ChangeFeed::from_config(streams, valkey).await;
    let sender = WebhookSender::new(hooks, PgDeliveryMarks::new(pg.clone()), WEBHOOK_RETRY)
        .map_err(BootError::Signals)?;
    drop(telemetry::feed::watch(meter, pg.diesel.clone(), &streams.changes_slot));
    let handlers: Vec<Arc<dyn ChangeHandler>> = vec![
        Arc::new(ScheduleOutbox::new(schedules)),
        Arc::new(sender),
        Arc::new(LiveEvents(live.clone())),
        Arc::new(LiveEnds(live)),
    ];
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
