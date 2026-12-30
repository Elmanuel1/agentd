use sessions::events::{
    AgentEvent, Event, EventId, EventPayload, ModelUsage, SpanEvent, SpanModelUsage, UserEvent,
};
use shared::{ContentBlock, Timestamp};

use super::*;
use crate::model::{ModelResponse, StopKind};
use crate::turn::compact::checkpoint::{Checkpoint, attempt, view};
use crate::turn::compact::previous::previous_call;
use crate::turn::history::{Kept, cut_marker};
use crate::turn::sent::beside;

const SCENARIOS: &str = include_str!("../../../../../../.specs/bedrock-provider/test-scenarios.md");
const MODEL: &str = "bedrock/amazon.nova-pro-v1:0";

/// One thread's log as the loop writes it.
#[derive(Default)]
pub(crate) struct Log {
    events: Vec<Event>,
    kept: Kept,
}

impl Log {
    fn push(&mut self, payload: impl Into<EventPayload>) -> EventId {
        let mut event = Event::new(payload.into());
        event.processed_at = Some(Timestamp::now());
        self.events.push(event);
        self.events.last().unwrap().id.clone()
    }

    fn end(&mut self, start: EventId, input: u64, is_error: bool) -> EventId {
        let tokens = ModelUsage { input_tokens: input, ..ModelUsage::default() };
        let model_usage = SpanModelUsage { tokens, ..SpanModelUsage::default() };
        self.push(SpanEvent::ModelRequestEnd { model_request_start_id: start, is_error, model_usage })
    }

    /// The user speaks and `model` answers, stopping on `stop`.
    pub(crate) fn turn(&mut self, model: &str, input: u64, stop: StopKind) {
        self.push(UserEvent::Message { content: vec![ContentBlock::text("go on")] });
        let start = self.push(SpanEvent::ModelRequestStart {});
        self.kept.insert(start.clone(), beside(&[], model));
        self.push(AgentEvent::Message { content: vec![ContentBlock::text("done")] });
        let end = self.end(start, input, false);
        let reply = ModelResponse { stop, ..ModelResponse::default() };
        self.kept.extend(cut_marker(None, &reply, true).map(|k| (end, k)));
    }

    /// A compaction by `model`; it leaves a checkpoint over all but the last
    /// two calls when `leaves`.
    pub(crate) fn compaction(&mut self, model: &str, leaves: bool, failed: bool) {
        let events: Vec<&Event> = self.events.iter().collect();
        let prompt = view(&events, &self.kept).prompt;
        let through = summary::cut(&prompt).and_then(|cut| prompt.get(cut - 1)).map(|e| e.id.clone());
        let start = self.push(SpanEvent::ModelRequestStart {});
        self.kept.insert(start.clone(), attempt(model));
        self.end(start, 15_000, failed);
        let Some(through) = through.filter(|_| leaves) else { return };
        let checkpoint = Checkpoint {
            through,
            through_seq: 1,
            from_seq: None,
            continued: 0,
            model: model.into(),
            block: None,
            summary: Some("so far".into()),
        };
        let compacted = self.push(AgentEvent::ThreadContextCompacted {});
        self.kept.insert(compacted, checkpoint.kept());
    }

    fn next(&self, tier: Tier, model: &str) -> Next {
        let events: Vec<&Event> = self.events.iter().collect();
        next(&view(&events, &self.kept), tier, model)
    }

    pub(crate) fn previous(&self, model: &str) -> Option<crate::model::PreviousCall> {
        let events: Vec<&Event> = self.events.iter().collect();
        previous_call(&events, &self.kept, model)
    }
}

/// A thread of `turns` ordinary calls.
fn thread(turns: usize) -> Log {
    let mut log = Log::default();
    for _ in 0..turns {
        log.turn(MODEL, 1_000, StopKind::EndTurn);
    }
    log
}

fn compacts(next: Next, why: &str) -> bool {
    matches!(next, Next::Compact { reason, .. } if reason == why)
}

/// Every row of table C: whether the step compacts before its turn's call,
/// and what a full context window leads to after it.
#[test]
fn c_scenarios() {
    let mut rows = 0;
    let row = |l: &&str| l.strip_prefix("| C").is_some_and(|rest| rest.starts_with(char::is_numeric));
    for line in SCENARIOS.lines().filter(row) {
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        let [scenario, _, _, size, stop, previous, _, expected, _] = cells.as_slice() else {
            panic!("{line}")
        };
        let mut log = thread(4);
        match *previous {
            "a turn" => {}
            "a compaction that left a checkpoint" => log.compaction(MODEL, true, false),
            "a compaction that left no checkpoint" => log.compaction(MODEL, false, false),
            "a compaction that failed" => log.compaction(MODEL, false, true),
            other => panic!("{scenario}: {other}"),
        }
        let tier = match *size {
            "exactly 80%" | "over 80%" => Tier::Compact,
            _ => Tier::Whole,
        };
        let first = log.next(tier, MODEL);
        let crowded_turn = tier == Tier::Compact && *previous == "a turn";
        assert_eq!(compacts(first, "estimate"), crowded_turn, "{scenario}: {expected}");
        assert_eq!(first == Next::Turn, !crowded_turn, "{scenario}: {expected}");
        if crowded_turn {
            log.compaction(MODEL, true, false);
            assert_eq!(log.next(tier, MODEL), Next::Turn, "{scenario}: the turn follows the compaction");
        }
        if *stop == "model_context_window_exceeded" {
            log.turn(MODEL, 1_000, StopKind::ContextFull);
            let after = log.next(Tier::Whole, MODEL);
            let fails = expected.contains("the step fails fatal");
            assert_eq!(matches!(after, Next::Overflowed(_)), fails, "{scenario}: {expected}");
            assert_eq!(compacts(after, "context_full"), !fails, "{scenario}: {expected}");
        }
        rows += 1;
    }
    assert_eq!(rows, 407);
}

#[test]
fn e35_a_full_window_with_nothing_to_cut_fails() {
    let mut log = Log::default();
    log.turn(MODEL, 1_000, StopKind::ContextFull);
    assert!(matches!(log.next(Tier::Whole, MODEL), Next::Overflowed(why) if why.contains("nothing left")));
}

#[test]
fn e36_e63_a_window_filled_again_right_after_a_compaction_fails() {
    for (leaves, failed) in [(true, false), (false, false), (false, true)] {
        let mut log = thread(4);
        log.turn(MODEL, 1_000, StopKind::ContextFull);
        assert!(compacts(log.next(Tier::Whole, MODEL), "context_full"), "E37: whatever the estimate");
        log.compaction(MODEL, leaves, failed);
        assert_eq!(log.next(Tier::Compact, MODEL), Next::Turn);
        log.turn(MODEL, 1_000, StopKind::ContextFull);
        assert!(matches!(log.next(Tier::Whole, MODEL), Next::Overflowed(_)));
    }
}

#[test]
fn e64_e65_a_changed_model_compacts_again_when_there_is_something_to_cut() {
    let mut log = thread(4);
    log.compaction("claude-opus-5-5", true, false);
    assert_eq!(log.next(Tier::Whole, MODEL), Next::Turn, "E65: two calls since the checkpoint");
    log.turn(MODEL, 1_000, StopKind::EndTurn);
    assert!(compacts(log.next(Tier::Whole, MODEL), "estimate"), "E64");
}
