#![allow(clippy::indexing_slicing)]

use std::time::Duration;

use futures::FutureExt;
use redis::AsyncCommands;
use sessions::events::{Event, SessionEvent};
use sessions::live::LiveItem;
use shared::Timestamp;

use super::*;
use crate::test_valkeys;

fn event() -> LiveItem {
    let mut event = Event::new(SessionEvent::StatusRunning {}.into());
    event.processed_at = Some(Timestamp::now());
    LiveItem::Event { event: Box::new(event), committed_at: Timestamp::now() }
}

fn session() -> (WorkspaceId, SessionId) {
    (WorkspaceId::new("wrkspc_live"), SessionId::generate())
}

/// Until the subscriber hears a notice for `id`, or 5 s.
async fn heard(rx: &mut broadcast::Receiver<Notice>, id: &SessionId) -> Notice {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let notice = tokio::time::timeout_at(deadline, rx.recv()).await.unwrap().unwrap();
        match &notice {
            Notice::Appended { session, .. } if session == id => return notice,
            _ => {}
        }
    }
}

#[test]
fn a_channel_names_its_session() {
    let (ws, id) = session();
    let channel = channel(&ws, &id);
    assert_eq!(channel, format!("agentd:live:{{wrkspc_live:{id}}}"));
    assert_eq!(session_of(&channel), Some(id));
    assert_eq!(session_of("agentd:sessions"), None);
    assert_eq!(number("0-42"), Some(42));
}

#[test]
fn a_push_that_does_not_decode_is_a_missed_notice() {
    let (ws, id) = session();
    let heard = Heard::Message { channel: channel(&ws, &id), payload: "{\"epoch\": 7}".into() };
    assert!(matches!(notice(heard), Some(Notice::Missed(Some(missed))) if missed == id));
}

#[tokio::test]
async fn entries_are_numbered_one_after_another_within_an_epoch() {
    for valkey in test_valkeys() {
        let live = ValkeyLive::connect(&valkey).unwrap();
        let (ws, id) = session();
        assert_eq!(live.mark(&ws, &id).await.unwrap(), None, "no key yet");
        live.append(&ws, &id, &[event(), event()]).await.unwrap();
        live.append(&ws, &id, &[LiveItem::Archived]).await.unwrap();
        let mark = live.mark(&ws, &id).await.unwrap().unwrap();
        assert_eq!(mark.top, 3);
        let all = live.history(&ws, &id, &mark.epoch, 0).await.unwrap().unwrap();
        assert_eq!(all.iter().map(|e| e.n).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(all[2].item, LiveItem::Archived);
        let after = live.history(&ws, &id, &mark.epoch, 2).await.unwrap().unwrap();
        assert_eq!(after.len(), 1);
        assert!(live.history(&ws, &id, &mark.epoch, 3).await.unwrap().unwrap().is_empty());
        assert_eq!(live.history(&ws, &id, "another", 0).await.unwrap(), None, "another epoch");
    }
}

#[tokio::test]
async fn an_item_appended_again_keeps_its_number_and_is_pushed_again() {
    for valkey in test_valkeys() {
        let (writer, reader) = (ValkeyLive::connect(&valkey).unwrap(), ValkeyLive::connect(&valkey).unwrap());
        let (ws, id) = session();
        let (first, again) = (event(), event());
        writer.append(&ws, &id, &[first.clone(), LiveItem::Archived]).await.unwrap();
        let mut rx = reader.notices();
        reader.listen(&ws, &id).await.unwrap();
        writer.append(&ws, &id, &[first, again.clone(), LiveItem::Archived]).await.unwrap();
        let Notice::Appended { entries, .. } = heard(&mut rx, &id).await else { panic!("an append") };
        assert_eq!(entries.iter().map(|e| e.n).collect::<Vec<_>>(), [1, 2, 3], "in number order");
        let mark = writer.mark(&ws, &id).await.unwrap().unwrap();
        assert_eq!(mark.top, 3, "only the new item is stored");
        let all = writer.history(&ws, &id, &mark.epoch, 0).await.unwrap().unwrap();
        assert_eq!(all.iter().map(|e| e.n).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(all[2].item, again);
        reader.unlisten(&ws, &id);
    }
}

#[tokio::test]
async fn a_new_key_starts_a_new_epoch() {
    for valkey in test_valkeys() {
        let live = ValkeyLive::connect(&valkey).unwrap();
        let (ws, id) = session();
        live.append(&ws, &id, &[event()]).await.unwrap();
        let first = live.mark(&ws, &id).await.unwrap().unwrap();
        let mut conn = valkey.connection().await.unwrap();
        let key = channel(&ws, &id);
        let _: () = conn.del(&[key.clone(), format!("{key}:meta")]).await.unwrap();
        live.append(&ws, &id, &[event()]).await.unwrap();
        let second = live.mark(&ws, &id).await.unwrap().unwrap();
        assert_ne!(second.epoch, first.epoch);
        assert_eq!(second.top, 1);
        assert_eq!(live.history(&ws, &id, &first.epoch, 0).await.unwrap(), None);
    }
}

#[tokio::test]
async fn the_stream_keeps_about_a_hundred_and_expires() {
    for valkey in test_valkeys() {
        let live = ValkeyLive::connect(&valkey).unwrap();
        let (ws, id) = session();
        let items: Vec<LiveItem> = (0..300).map(|_| event()).collect();
        live.append(&ws, &id, &items).await.unwrap();
        let mark = live.mark(&ws, &id).await.unwrap().unwrap();
        assert_eq!(mark.top, 300);
        let mut conn = valkey.connection().await.unwrap();
        let key = channel(&ws, &id);
        let len: usize = conn.xlen(&key).await.unwrap();
        assert!((KEPT..300).contains(&len), "{len}");
        assert_eq!(live.history(&ws, &id, &mark.epoch, 0).await.unwrap(), None, "trimmed");
        let known: usize = conn.zcard(format!("{key}:known")).await.unwrap();
        assert_eq!(known, KEPT, "as many known items as entries kept");
        for k in [key.clone(), format!("{key}:meta"), format!("{key}:known")] {
            let ttl: i64 = conn.pttl(&k).await.unwrap();
            assert!(ttl > 0 && ttl <= TTL.as_millis() as i64, "{k}: {ttl}");
        }
    }
}

#[tokio::test]
async fn a_listener_hears_its_session_s_entries_only() {
    for valkey in test_valkeys() {
        let (writer, reader) = (ValkeyLive::connect(&valkey).unwrap(), ValkeyLive::connect(&valkey).unwrap());
        let ((ws, id), (_, other)) = (session(), session());
        let mut rx = reader.notices();
        reader.listen(&ws, &id).await.unwrap();
        writer.append(&ws, &other, &[event()]).await.unwrap();
        writer.append(&ws, &id, &[event(), LiveItem::Deleted]).await.unwrap();
        let Notice::Appended { epoch, entries, .. } = heard(&mut rx, &id).await else { panic!("an append") };
        assert_eq!(entries.iter().map(|e| e.n).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(entries[1].item, LiveItem::Deleted);
        assert_eq!(reader.mark(&ws, &id).await.unwrap().unwrap().epoch, epoch);
        while let Ok(n) = rx.try_recv() {
            assert!(!matches!(n, Notice::Appended { session, .. } if session == other), "not listened to");
        }
        reader.unlisten(&ws, &id);
    }
}

#[tokio::test]
async fn a_listen_nobody_waits_for_is_undone() {
    for valkey in test_valkeys() {
        let writer = ValkeyLive::connect(&valkey).unwrap();
        let (tx, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let listener = Listener::start(
            &valkey,
            Box::new(move |h| {
                if let Heard::Message { channel, .. } = h {
                    let _ = tx.send(channel);
                }
            }),
        );
        let ((ws, held), (_, abandoned)) = (session(), session());
        let (held_ch, abandoned_ch) = (channel(&ws, &held), channel(&ws, &abandoned));
        listener.listen(&held_ch).await.unwrap();
        // Polled once, then dropped: each listen is sent and nobody waits for its answer.
        for ch in [&held_ch, &abandoned_ch] {
            assert!(listener.listen(ch).now_or_never().is_none());
        }
        // Commands run in order: once this one is done, so are the two before it.
        listener.listen(&channel(&ws, &SessionId::generate())).await.unwrap();
        writer.append(&ws, &held, &[event()]).await.unwrap();
        writer.append(&ws, &abandoned, &[event()]).await.unwrap();
        let first = tokio::time::timeout(Duration::from_secs(5), heard.recv()).await.unwrap();
        assert_eq!(first, Some(held_ch.clone()), "the listen that was waited for stays");
        listener.unlisten(&held_ch);
        listener.listen(&channel(&ws, &SessionId::generate())).await.unwrap();
        writer.append(&ws, &held, &[event()]).await.unwrap();
        let after = tokio::time::timeout(Duration::from_millis(500), heard.recv()).await;
        assert!(after.is_err(), "nothing listens to either channel: {after:?}");
    }
}
