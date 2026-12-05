//! Spawning tasks that keep the caller's span.

use std::future::Future;

use tokio::task::JoinHandle;
use tracing::Instrument;

/// `tokio::spawn`, with the task running inside the span current at the call,
/// so its spans and statements join the caller's trace. A task spawned with no
/// current span starts a trace of its own at each operation.
pub fn spawn<F>(task: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(task.in_current_span())
}

/// `tokio::spawn` for a task that outlives its caller (a loop, a subscription,
/// a stream's tail): it runs under no span, so each operation it runs starts a
/// trace of its own instead of joining a caller's trace that never ends.
pub fn detach<F>(task: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(task.instrument(tracing::Span::none()))
}
