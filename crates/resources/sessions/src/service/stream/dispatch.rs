//! Hands the live stream's notices to the tails of this replica.

use std::sync::Weak;
use std::sync::atomic::Ordering;

use parking_lot::Mutex;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc};

use super::{Tail, TailMap};
use crate::live::Notice;

/// Give `notice` to `tail`, never waiting: a full tail is marked behind instead.
fn hand(tail: &Tail, notice: Notice) {
    if let Err(mpsc::error::TrySendError::Full(notice)) = tail.inbox.try_send(notice) {
        tail.behind.store(true, Ordering::Relaxed);
        // The tail may have emptied its inbox before the mark: a notice that now fits wakes it to see it.
        let _ = tail.inbox.try_send(notice);
    }
}

/// Hand each notice to its session's tail here.
pub(super) async fn dispatch(mut rx: broadcast::Receiver<Notice>, tails: Weak<Mutex<TailMap>>) {
    loop {
        let notice = rx.recv().await;
        let Some(tails) = tails.upgrade() else { return };
        let tails = tails.lock();
        match &notice {
            Ok(n @ (Notice::Appended { session: id, .. } | Notice::Missed(Some(id)))) => {
                let both = [true, false].map(|ends| tails.get(&(id.clone(), ends)));
                both.into_iter().flatten().for_each(|t| hand(t, n.clone()));
            }
            // Notices were missed: every tail reads what it missed.
            Ok(Notice::Missed(None)) | Err(RecvError::Lagged(_)) => {
                tails.values().for_each(|t| hand(t, Notice::Missed(None)));
            }
            Err(RecvError::Closed) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use tokio::sync::watch;

    use super::*;

    #[test]
    fn a_full_tail_is_marked_behind_and_the_dispatcher_does_not_wait() {
        let ((inbox, mut held), (_, started)) = (mpsc::channel(1), watch::channel(None));
        let tx = broadcast::channel(1).0;
        let tail = Tail { tx, inbox, behind: Arc::default(), subscribers: 1, started };
        hand(&tail, Notice::Missed(None));
        assert!(!tail.behind.load(Ordering::Relaxed));
        hand(&tail, Notice::Missed(None));
        assert!(tail.behind.load(Ordering::Relaxed), "the second notice did not fit");
        assert!(matches!(held.try_recv().unwrap(), Notice::Missed(None)));
    }
}
