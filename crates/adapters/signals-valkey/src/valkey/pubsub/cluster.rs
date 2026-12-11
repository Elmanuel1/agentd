//! The subscriber on a cluster: `SSUBSCRIBE` on a connection that follows the
//! slots and resubscribes by itself, so a confirmation nobody asked for marks
//! a subscription that may have missed messages.

use std::collections::HashSet;

use redis::PushKind;
use redis::cluster_async::ClusterConnection;
use tokio::sync::mpsc;

use super::{Channels, Command, Commands, Hear, Heard, RECONNECT, first, last};
use crate::valkey::{Valkey, cluster_builder};

pub(super) async fn cluster(valkey: Valkey, mut commands: Commands, hear: Hear) {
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
                    if done.send(Ok(())).is_err() {
                        last(&mut channels, &channel);
                    }
                }
                Some(Command::Listen(channel, done)) => {
                    asked.insert(channel.clone());
                    let subscribed = conn.ssubscribe(&channel).await;
                    tracing::debug!(%channel, ok = subscribed.is_ok(), "live: subscribed to a session's channel");
                    if subscribed.is_err() {
                        asked.remove(&channel);
                        last(&mut channels, &channel);
                    }
                    // A caller that stopped waiting is not listening.
                    if let Err(Ok(())) = done.send(subscribed) {
                        unlisten(&mut conn, &mut channels, &channel).await;
                    }
                }
                Some(Command::Unlisten(channel)) => unlisten(&mut conn, &mut channels, &channel).await,
            },
            Some(push) = pushes.recv() => {
                let text = |i: usize| push.data.get(i).and_then(|v| redis::from_redis_value_ref::<String>(v).ok());
                match (&push.kind, text(0)) {
                    (PushKind::SMessage, Some(channel)) => {
                        tracing::debug!(%channel, "live: heard a session's channel");
                        if let Some(payload) = text(1) {
                            hear(Heard::Message { channel, payload });
                        }
                    }
                    (PushKind::SSubscribe, Some(channel)) if !asked.remove(&channel) => {
                        tracing::debug!(%channel, "live: a session's channel was subscribed again");
                        hear(Heard::Missed(Some(channel)));
                    }
                    (PushKind::Disconnection, _) => {
                        tracing::debug!("live: the cluster subscriber disconnected");
                        hear(Heard::Missed(None));
                    }
                    (kind, channel) => tracing::debug!(?kind, ?channel, "live: the cluster subscriber passed over a push"),
                }
            }
        }
    }
}

#[tracing::instrument(skip_all, name = "signals.valkey.valkey::pubsub::cluster::unlisten")]
async fn unlisten(conn: &mut ClusterConnection, channels: &mut Channels, channel: &str) {
    tracing::debug!(%channel, listening = channels.get(channel).copied().unwrap_or(0), "live: a listener of a session's channel left");
    if last(channels, channel)
        && let Err(e) = conn.sunsubscribe(channel).await
    {
        tracing::warn!(error = %e, "live: could not unsubscribe a session's channel");
    }
}
