//! A reply the output cap cut off, and the calls that continue it.

use super::*;

fn said(text: &str) -> Event {
    ev(AgentEvent::Message { content: vec![ContentBlock::text(text)] })
}

/// `end` of `s`, kept as continued.
fn continued(s: &Event, kept: &mut Kept) -> Event {
    let e = end(s);
    kept.insert(e.id.clone(), json!({"list_cost_nanos": 1, CONTINUED: true}));
    e
}

#[test]
fn a_continued_reply_is_followed_by_a_user_turn_asking_for_the_rest() {
    let mut kept = Kept::new();
    let (s1, thought) = (start(), ev(AgentEvent::Thinking { content: None }));
    kept.insert(
        thought.id.clone(),
        json!({"thinking": [{"type": "thinking", "thinking": "", "signature": "sig"}]}),
    );
    let e1 = continued(&s1, &mut kept);
    let events = [user("extract"), s1, thought, said("rows 1-40"), e1];
    let h = rebuild(&events.iter().collect::<Vec<_>>(), &HashMap::new(), &kept);
    assert!(h.awaits_model(), "the next call continues it");
    assert_eq!(
        h.messages,
        [
            Message { role: Role::User, content: vec![Block::text("extract")] },
            Message {
                role: Role::Assistant,
                content: vec![
                    Block::Thinking { thinking: String::new(), signature: "sig".into() },
                    Block::text("rows 1-40")
                ]
            },
            Message { role: Role::User, content: vec![Block::text(CONTINUE)] },
        ]
    );
}

#[test]
fn a_continuation_that_finishes_ends_the_conversation_on_its_reply() {
    let mut kept = Kept::new();
    let (s1, s2) = (start(), start());
    let e1 = continued(&s1, &mut kept);
    let events = [user("extract"), s1, said("rows 1-40"), e1, s2.clone(), said("rows 41-80"), end(&s2)];
    let h = rebuild(&events.iter().collect::<Vec<_>>(), &HashMap::new(), &kept);
    assert!(!h.awaits_model());
    let roles: Vec<Role> = h.messages.iter().map(|m| m.role).collect();
    assert_eq!(roles, [Role::User, Role::Assistant, Role::User, Role::Assistant]);
}

#[test]
fn a_turn_counts_the_run_of_continued_calls_it_ends_with() {
    let mut kept = Kept::new();
    let (s1, s2, s3, s4) = (start(), start(), start(), start());
    let (e1, e3, e4) = (continued(&s1, &mut kept), continued(&s3, &mut kept), continued(&s4, &mut kept));
    let queued = Event { processed_at: None, ..user("later") };
    let events = [
        user("one"),
        s1,
        said("a"),
        e1,
        s2.clone(),
        said("b"),
        end(&s2),
        user("two"),
        s3,
        said("c"),
        e3,
        s4,
        said("d"),
        e4,
        queued,
    ];
    let all: Vec<&Event> = events.iter().collect();
    assert_eq!(continuations(&all, &kept), 2, "this turn's two, not the last turn's");
    assert_eq!(continuations(&all[..7], &kept), 1, "the first turn's, through the reply that finished it");
    assert_eq!(continuations(&all[..4], &kept), 1);
}

#[test]
fn tool_calls_within_a_turn_keep_its_count() {
    // Cut off, continued into a tool call, then cut off again: one turn, two
    // continuations.
    let mut kept = Kept::new();
    let (s1, s2, s3) = (start(), start(), start());
    let call = tool_use("bash", "allow");
    let (e1, e3) = (continued(&s1, &mut kept), continued(&s3, &mut kept));
    let events = [
        user("go"),
        s1,
        said("a"),
        e1,
        s2.clone(),
        call.clone(),
        end(&s2),
        result(&call, "ok"),
        s3,
        said("b"),
        e3,
    ];
    let all: Vec<&Event> = events.iter().collect();
    assert_eq!(continuations(&all, &kept), 2);
}

#[test]
fn the_text_so_far_is_the_continued_calls_the_log_ends_with() {
    let mut kept = Kept::new();
    let (s0, s1, s2) = (start(), start(), start());
    let (e1, e2) = (continued(&s1, &mut kept), continued(&s2, &mut kept));
    let events = [
        user("go"),
        s0.clone(),
        said("earlier reply"),
        end(&s0),
        s1,
        said("{\"result\": \"satis"),
        e1,
        s2,
        said("fied\""),
        e2,
    ];
    let all: Vec<&Event> = events.iter().collect();
    assert_eq!(
        continued_text(&all, &kept),
        "{\"result\": \"satisfied\"",
        "joined as written, the finished reply left out"
    );
    assert_eq!(continued_text(&all[..4], &kept), "", "the last call was not continued");
}

#[test]
fn a_compaction_inside_a_continued_reply_keeps_the_text_before_it() {
    let mut kept = Kept::new();
    let (s0, s1, compaction, s2) = (start(), start(), start(), start());
    kept.insert(compaction.id.clone(), crate::turn::compact::checkpoint::attempt("m"));
    let (e1, e2) = (continued(&s1, &mut kept), continued(&s2, &mut kept));
    let failed = ev(SpanEvent::ModelRequestEnd {
        model_request_start_id: compaction.id.clone(),
        is_error: true,
        model_usage: SpanModelUsage::default(),
    });
    let events = [
        user("go"),
        s0.clone(),
        said("finished"),
        end(&s0),
        s1,
        said("{\"result\": \"satis"),
        e1,
        compaction.clone(),
        end(&compaction),
        ev(AgentEvent::ThreadContextCompacted {}),
        s2,
        said("fied\""),
        e2,
    ];
    let all: Vec<&Event> = events.iter().collect();
    assert_eq!(continued_text(&all, &kept), "{\"result\": \"satisfied\"", "the compaction is passed over");
    assert_eq!(
        continued_text(&all[..10], &kept),
        "{\"result\": \"satis",
        "the next call continues the reply"
    );
    let after_failed: Vec<&Event> = all[..8].iter().copied().chain([&failed]).collect();
    assert_eq!(
        continued_text(&after_failed, &kept),
        "{\"result\": \"satis",
        "a failed compaction keeps it too"
    );
    let after_finished: Vec<&Event> = all[..4].iter().copied().chain(all[7..10].iter().copied()).collect();
    assert_eq!(continued_text(&after_finished, &kept), "", "a finished reply is not continued");
    assert!(continues_across_compaction(&all[..10], &kept), "the step reads the thread whole");
    assert!(!continues_across_compaction(&all[..7], &kept), "no compaction inside the reply");
    assert!(!continues_across_compaction(&after_finished, &kept), "nothing to continue");
}

#[test]
fn br_93_a_checkpoint_inside_a_turn_keeps_the_count_of_its_continuations() {
    use crate::turn::compact::checkpoint::{Checkpoint, attempt, uncovered};
    use crate::turn::sent::{as_sent, beside};

    let mut kept = Kept::new();
    let (first, second, third) = (user("first"), user("second"), user("third"));
    let (s1, s2, s3, s4, compaction) = (start(), start(), start(), start(), start());
    let (e3, call) = (continued(&s3, &mut kept), tool_use("bash", "allow"));
    let compacted = ev(AgentEvent::ThreadContextCompacted {});
    let cp = Checkpoint {
        through: third.id.clone(),
        through_seq: 6,
        from_seq: Some(6),
        continued: 0,
        model: "m".into(),
        block: None,
        summary: None,
    };
    for (s, took) in [(&s1, Some(&first)), (&s2, Some(&second)), (&s3, Some(&third)), (&s4, None)] {
        let took: Vec<EventId> = took.into_iter().map(|e| e.id.clone()).collect();
        kept.insert(s.id.clone(), beside(&took, "m"));
    }
    kept.insert(compaction.id.clone(), attempt("m"));
    kept.insert(compacted.id.clone(), cp.kept());
    let whole = [
        first.clone(),
        s1.clone(),
        end(&s1),
        second.clone(),
        s2.clone(),
        third.clone(),
        s3,
        said("a"),
        e3,
        s4.clone(),
        call.clone(),
        end(&s4),
        result(&call, "ok"),
        compaction.clone(),
        end(&compaction),
        compacted,
    ];
    for (e, seq) in whole.iter().zip(1_i64..) {
        kept.entry(e.id.clone()).or_insert_with(|| json!({}))["seq"] = seq.into();
    }
    // A read from the checkpoint: the client's messages, and all from `third` on.
    let cut = [&[first, second][..], &whole[5..]].concat();
    for read in [&whole[..], &cut] {
        let own = uncovered(&read.iter().collect::<Vec<_>>(), &kept);
        assert_eq!(continuations(&as_sent(&own, &kept), &kept), 1);
    }
}

#[test]
fn br_93_a_checkpoint_carries_the_continuations_the_next_read_leaves_out() {
    use crate::turn::compact::checkpoint::Checkpoint;
    use crate::turn::history::cutoff::continuations_below;

    let mut kept = Kept::new();
    let (s1, s2, s3) = (start(), start(), start());
    let (e1, e2) = (continued(&s1, &mut kept), continued(&s2, &mut kept));
    let compacted = ev(AgentEvent::ThreadContextCompacted {});
    let checkpoint = |continued| Checkpoint {
        through: s1.id.clone(),
        through_seq: 4,
        from_seq: Some(4),
        continued,
        model: "m".into(),
        block: None,
        summary: None,
    };
    let whole = [user("go"), s1.clone(), e1, s2.clone(), e2, compacted.clone(), s3.clone(), end(&s3)];
    kept.insert(compacted.id.clone(), checkpoint(3).kept());
    for (e, seq) in whole.iter().zip(1_i64..) {
        kept.entry(e.id.clone()).or_insert_with(|| json!({}))["seq"] = seq.into();
    }
    let all: Vec<&Event> = whole.iter().collect();
    assert_eq!(
        continuations_below(&all[..5], &kept, 4),
        1,
        "the first call's, which a read from 4 leaves out"
    );
    assert_eq!(continuations(&all, &kept), 2, "a thread read whole counts its own");
    assert_eq!(continuations(&all[3..], &kept), 4, "the read's one and the checkpoint's three");
    assert_eq!(continuations_below(&all[3..], &kept, 7), 4, "the next checkpoint carries them on");
    let next = user("next");
    assert_eq!(continuations(&[&all[3..], &[&next]].concat(), &kept), 0, "a new turn starts at none");
}
