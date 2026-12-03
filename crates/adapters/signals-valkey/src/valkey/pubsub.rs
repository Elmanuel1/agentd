//! A replica's subscriptions to the sessions' live channels, which change as
//! streams open and close. Standalone: `SUBSCRIBE` on one connection, made
//! again with every channel when it drops. A cluster: `SSUBSCRIBE` on a
//! connection that follows the slots and resubscribes by itself. Either way a
//! subscription that may have missed messages is reported.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use futures::{FutureExt, StreamExt};
use redis::{Client, ErrorKind, PushKind, RedisError, RedisResult};
use tokio::sync::{mpsc, oneshot};

use super::{Node, Valkey, cluster_builder};

/// How long the subscriber waits before connecting again.
const RECONNECT: Duration = Duration::from_secs(1);

/// What the subscriber hears.
pub(crate) enum Heard {
    /// A message on `channel`.
    Message { channel: String, payload: String },
    /// Messages on `channel`, or on every channel when `None`, may have been missed.
    Missed(Option<String>),
}

/// Where the subscriber hands what it hears.
pub(crate) type Hear = Box<dyn Fn(Heard) + Send + Sync>;

enum Command {
    Listen(String, oneshot::Sender<RedisResult<()>>),
    Unlisten(String),
}

type Commands = mpsc::UnboundedReceiver<Command>;

/// The subscriber's commands; it stops when the last clone goes.
#[derive(Clone)]
pub(crate) struct Listener(mpsc::UnboundedSender<Command>);

impl Listener {
    /// Start the subscriber on `valkey`, handing what it hears to `hear`.
    pub(crate) fn start(valkey: &Valkey, hear: Hear) -> Self {
        let (tx, commands) = mpsc::unbounded_channel();
        let subscriber = match &valkey.node {
            Node::Single(client) => standalone(client.as_ref().clone(), commands, hear).boxed(),
            Node::Cluster(..) => cluster(valkey.clone(), commands, hear).boxed(),
        };
        drop(tokio::spawn(subscriber));
        Self(tx)
    }

    /// Subscribe to `channel`; done once Valkey confirms it.
    pub(crate) async fn listen(&self, channel: &str) -> RedisResult<()> {
        let (done, confirmed) = oneshot::channel();
        self.0.send(Command::Listen(channel.to_owned(), done)).map_err(|_| stopped())?;
        confirmed.await.map_err(|_| stopped())?
    }

    pub(crate) fn unlisten(&self, channel: &str) {
        let _ = self.0.send(Command::Unlisten(channel.to_owned()));
    }
}

fn stopped() -> RedisError {
    RedisError::from((ErrorKind::Io, "the subscriber stopped"))
}

/// The channels listened to, each with how many listen to it here.
type Channels = HashMap<String, usize>;

/// Count one more listener of `channel`; true when it is the first.
fn first(channels: &mut Channels, channel: &str) -> bool {
    let count = channels.entry(channel.to_owned()).or_default();
    *count += 1;
    *count == 1
}

/// Count one listener of `channel` less; true when it was the last.
fn last(channels: &mut Channels, channel: &str) -> bool {
    let Some(count) = channels.get_mut(channel) else { return false };
    *count -= 1;
    let gone = *count == 0;
    if gone {
        channels.remove(channel);
    }
    gone
}

async fn standalone(client: Client, mut commands: Commands, hear: Hear) {
    let mut channels = Channels::new();
    loop {
        match subscribed(&client, &mut commands, &mut channels, &hear).await {
            Ok(()) => return,
            Err(e) => tracing::warn!(error = %e, "live: the Valkey subscription dropped; subscribing again"),
        }
        tokio::time::sleep(RECONNECT).await;
    }
}

/// One connection's subscriptions, until the commands end (`Ok`) or it drops.
async fn subscribed(
    client: &Client,
    commands: &mut Commands,
    channels: &mut Channels,
    hear: &Hear,
) -> RedisResult<()> {
    let (mut sink, mut messages) = client.get_async_pubsub().await?.split();
    if !channels.is_empty() {
        sink.subscribe(channels.keys().collect::<Vec<_>>()).await?;
        hear(Heard::Missed(None));
    }
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                None => return Ok(()),
                Some(Command::Listen(channel, done)) => {
                    let subscribed = match first(channels, &channel) {
                        true => sink.subscribe(&channel).await,
                        false => Ok(()),
                    };
                    if subscribed.is_err() {
                        last(channels, &channel);
                    }
                    let _ = done.send(subscribed);
                }
                Some(Command::Unlisten(channel)) => {
                    if last(channels, &channel) {
                        sink.unsubscribe(&channel).await?;
                    }
                }
            },
            message = messages.next() => {
                let message = message.ok_or_else(|| RedisError::from((ErrorKind::Io, "the subscription ended")))?;
                if let Ok(payload) = message.get_payload::<String>() {
                    hear(Heard::Message { channel: message.get_channel_name().to_owned(), payload });
                }
            }
        }
    }
}

async fn cluster(valkey: Valkey, mut commands: Commands, hear: Hear) {
    let (pushes_tx, mut pushes) = mpsc::unbounded_channel();
    let client = match cluster_builder(&valkey.url, &valkey.root_cert).push_sender(pushes_tx).build() {
        Ok(client) => client,
        Err(e) => {
            tracing::error!(error = %e, "live: could not make the cluster subscriber");
            return;
        }
    };
    let mut conn = loop {
        match client.get_async_connection().await {
            Ok(conn) => break conn,
            Err(e) => {
                tracing::warn!(error = %e, "live: could not connect the cluster subscriber; trying again")
            }
        }
        tokio::time::sleep(RECONNECT).await;
    };
    // Channels this replica asked for and Valkey has not confirmed: any other
    // confirmation is the connection resubscribing after a move or a drop.
    let (mut asked, mut channels) = (HashSet::new(), Channels::new());
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                None => return,
                Some(Command::Listen(channel, done)) if !first(&mut channels, &channel) => {
                    let _ = done.send(Ok(()));
                }
                Some(Command::Listen(channel, done)) => {
                    asked.insert(channel.clone());
                    let subscribed = conn.ssubscribe(&channel).await;
                    if subscribed.is_err() {
                        asked.remove(&channel);
                        last(&mut channels, &channel);
                    }
                    let _ = done.send(subscribed);
                }
                Some(Command::Unlisten(channel)) => {
                    if last(&mut channels, &channel)
                        && let Err(e) = conn.sunsubscribe(&channel).await
                    {
                        tracing::warn!(error = %e, "live: could not unsubscribe a session's channel");
                    }
                }
            },
            Some(push) = pushes.recv() => {
                let text = |i: usize| push.data.get(i).and_then(|v| redis::from_redis_value_ref::<String>(v).ok());
                match (&push.kind, text(0)) {
                    (PushKind::SMessage, Some(channel)) => {
                        if let Some(payload) = text(1) {
                            hear(Heard::Message { channel, payload });
                        }
                    }
                    (PushKind::SSubscribe, Some(channel)) if !asked.remove(&channel) => {
                        hear(Heard::Missed(Some(channel)));
                    }
                    (PushKind::Disconnection, _) => hear(Heard::Missed(None)),
                    _ => {}
                }
            }
        }
    }
}
