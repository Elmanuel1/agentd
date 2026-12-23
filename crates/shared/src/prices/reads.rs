//! When this replica reads LiteLLM's list: whether its first read is still
//! under way, and how long until the next one.

use std::sync::LazyLock;
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

static FIRST: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::Sender::new(false));
static NEXT: LazyLock<watch::Sender<Option<Instant>>> = LazyLock::new(|| watch::Sender::new(None));

/// The replica's first read starts.
pub fn started() {
    FIRST.send_replace(true);
}

/// A read finished or failed; the next one starts in `next`.
pub fn ended(next: Duration) {
    NEXT.send_replace(Some(Instant::now() + next));
    FIRST.send_replace(false);
}

/// Wait for the first read to finish or fail. Returns at once in a process
/// that reads no list.
pub async fn first() {
    let mut reading = FIRST.subscribe();
    // The sender is a static, so it never closes.
    let _ = reading.wait_for(|reading| !reading).await;
}

/// Wait for a read that is due or under way to finish or fail. Returns at
/// once between reads, and in a process that reads no list.
pub async fn due() {
    let mut next = NEXT.subscribe();
    let _ = next.wait_for(|at| at.is_none_or(|at| at > Instant::now())).await;
    first().await;
}

/// How long until the next read starts.
#[must_use]
pub fn next() -> Duration {
    let at = *NEXT.borrow();
    at.map(|at| at.saturating_duration_since(Instant::now())).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn e103_e105_work_waits_for_the_first_read_to_end() {
        first().await;
        started();
        assert!(tokio::time::timeout(Duration::from_secs(20), first()).await.is_err());
        ended(Duration::from_secs(60));
        first().await;
        assert_eq!(next(), Duration::from_secs(60));
        tokio::time::advance(Duration::from_secs(45)).await;
        assert_eq!(next(), Duration::from_secs(15), "E41: what is left until the read");
        tokio::time::advance(Duration::from_secs(45)).await;
        assert_eq!(next(), Duration::ZERO);
        assert!(tokio::time::timeout(Duration::from_secs(20), due()).await.is_err(), "the read is under way");
        ended(Duration::from_secs(60));
        due().await;
    }
}
