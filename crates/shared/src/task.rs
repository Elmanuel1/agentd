//! Starting tasks that outlive their caller.

use std::future::Future;

use tokio::task::JoinHandle;
use tracing::Instrument;

/// `tokio::spawn` for a task that outlives its caller (a loop, a subscription,
/// a stream's tail, a webhook's retries): it runs under no span, so each operation it runs starts a
/// trace of its own instead of joining a caller's trace that never ends.
pub fn detach<F>(task: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(task.instrument(tracing::Span::none()))
}

#[cfg(test)]
mod tests {
    use tracing::Span;

    use super::*;

    #[tokio::test]
    async fn a_detached_task_runs_under_no_span() {
        let _guard = tracing::subscriber::set_default(tracing_subscriber::registry());
        let caller = async {
            let task = detach(async { Span::current().is_none() });
            (Span::current().is_none(), task.await.unwrap())
        };
        assert_eq!(caller.instrument(tracing::info_span!("caller")).await, (false, true));
    }
}
