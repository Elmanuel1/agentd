//! The model lists' signals: each read by its outcome, and each list's age.

use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, ObservableGauge};
use tokio::time::Instant;

struct Instruments {
    reads: Counter<u64>,
    /// Held so its callback stays registered.
    _age: ObservableGauge<f64>,
}

/// Each list's last successful read, or when the process began to follow it.
static SINCE: RwLock<Option<HashMap<&'static str, Instant>>> = RwLock::new(None);

fn instruments() -> &'static Instruments {
    static ONCE: OnceLock<Instruments> = OnceLock::new();
    ONCE.get_or_init(|| {
        let m = opentelemetry::global::meter("agentd");
        Instruments {
            reads: m
                .u64_counter("agentd.model.list_reads")
                .with_description("Model list reads, by list and outcome")
                .build(),
            _age: m
                .f64_observable_gauge("agentd.model.list_age")
                .with_unit("s")
                .with_description(
                    "Time since a model list was last read, or since start before its first read",
                )
                .with_callback(|gauge| {
                    for (list, age) in ages() {
                        gauge.observe(age, &[KeyValue::new("list", list)]);
                    }
                })
                .build(),
        }
    })
}

fn stamp(list: &'static str) {
    if let Ok(mut since) = SINCE.write() {
        since.get_or_insert_default().insert(list, Instant::now());
    }
}

fn ages() -> Vec<(&'static str, f64)> {
    let since = SINCE.read().map(|s| s.clone().unwrap_or_default()).unwrap_or_default();
    since.into_iter().map(|(list, at)| (list, at.elapsed().as_secs_f64())).collect()
}

/// The process reads `list` from now on.
pub(crate) fn follow(list: &'static str) {
    stamp(list);
    instruments();
}

/// A read of `list` ended.
pub(crate) fn read(list: &'static str, ok: bool) {
    if ok {
        stamp(list);
    }
    let outcome = if ok { "ok" } else { "error" };
    instruments().reads.add(1, &[KeyValue::new("list", list), KeyValue::new("outcome", outcome)]);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn e26_e69_a_list_ages_from_its_last_good_read_or_from_the_start() {
        let age = || ages().into_iter().find(|(list, _)| *list == "aging").unwrap().1;
        follow("aging");
        tokio::time::advance(Duration::from_secs(27 * 3600)).await;
        read("aging", false);
        assert_eq!(age(), 97_200.0);
        read("aging", true);
        tokio::time::advance(Duration::from_secs(86_401)).await;
        read("aging", false);
        assert_eq!(age(), 86_401.0);
    }
}
