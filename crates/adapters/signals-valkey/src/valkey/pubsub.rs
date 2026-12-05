//! A replica's subscriptions to the sessions' live channels, which change as
//! streams open and close. Standalone: `SUBSCRIBE` on one connection, made
//! again with every channel when it drops. A cluster: `SSUBSCRIBE` on a
//! connection that follows the slots and resubscribes by itself. Either way a
//! subscription that may have missed messages is reported.

use std::collections::HashMap;
use std::time::Duration;

use futures::{FutureExt, StreamExt};
use redis::{Client, ErrorKind, RedisError, RedisResult};
use tokio::sync::{mpsc, oneshot};

use super::{Node, Valkey};

mod cluster;
use cluster::cluster;

/// How long the subscriber waits before connecting again.
const RECONNECT: Duration = Duration::from_secs(1);

pub(crate) enum Heard {
    /// A message on `channel`.
    Message { channel: String, payload: String },
    /// Messages on `channel`, or on every channel when `None`, may have been missed.
    Missed(Option<String>),
}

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
        drop(shared::task::spawn(subscriber));
        Self(tx)
    }

    /// Subscribe to `channel`; done once Valkey confirms it.
    #[tracing::instrument(skip_all, name = "signals.valkey.valkey::pubsub::listen")]
    pub(crate) async fn listen(&self, channel: &str) -> RedisResult<()> {
        let (done, confirmed) = oneshot::channel();
        self.0.send(Command::Listen(channel.to_owned(), done)).map_err(|_| stopped())?;
        let mut waiting = Waiting { listener: self, channel, confirmed };
        (&mut waiting.confirmed).await.map_err(|_| stopped())?
    }

    pub(crate) fn unlisten(&self, channel: &str) {
        let _ = self.0.send(Command::Unlisten(channel.to_owned()));
    }
}

/// A listen its caller may stop waiting for. Once the subscriber counted it,
/// the caller undoes it; before that, the subscriber does.
struct Waiting<'a> {
    listener: &'a Listener,
    channel: &'a str,
    confirmed: oneshot::Receiver<RedisResult<()>>,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        // Closed first, so the subscriber's reply is either here or refused.
        self.confirmed.close();
        if let Ok(Ok(())) = self.confirmed.try_recv() {
            self.listener.unlisten(self.channel);
        }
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

#[tracing::instrument(skip_all, name = "signals.valkey.valkey::pubsub::standalone")]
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
#[tracing::instrument(skip_all, name = "signals.valkey.valkey::pubsub::subscribed")]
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
                    // A caller that stopped waiting is not listening.
                    if let Err(Ok(())) = done.send(subscribed)
                        && last(channels, &channel)
                    {
                        sink.unsubscribe(&channel).await?;
                    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_confirmed_listen_nobody_reads_is_undone() {
        let (tx, mut commands) = mpsc::unbounded_channel();
        let (listener, (done, confirmed)) = (Listener(tx), oneshot::channel());
        assert!(done.send(Ok(())).is_ok());
        drop(Waiting { listener: &listener, channel: "c", confirmed });
        assert!(matches!(commands.try_recv(), Ok(Command::Unlisten(c)) if c == "c"));
    }

    #[test]
    fn a_listen_read_or_refused_is_not_undone_by_its_caller() {
        let (tx, mut commands) = mpsc::unbounded_channel();
        let listener = Listener(tx);
        let (done, confirmed) = oneshot::channel::<RedisResult<()>>();
        drop(Waiting { listener: &listener, channel: "c", confirmed });
        assert!(done.send(Ok(())).is_err(), "the subscriber undoes it");
        let (done, mut confirmed) = oneshot::channel();
        assert!(done.send(Ok(())).is_ok());
        assert!(matches!(confirmed.try_recv(), Ok(Ok(()))));
        drop(Waiting { listener: &listener, channel: "c", confirmed });
        assert!(commands.try_recv().is_err());
    }
}
