use serde_json::{Value, json};
use sessions::events::{Event, EventId, EventPayload, ModelUsage, Rubric, SpanEvent, UserEvent};
use sessions::types::{OutcomeId, Session, ThreadId};
use shared::Timestamp;

use super::grade::{self, active};
use super::reply::{Call, led};
use super::stall::stalled;
use super::turn::Turn;
use crate::model::{Block, ModelResponse, ModelTool, StopKind};
use crate::turn::history::Kept;
use crate::turn::policy::{Disposition, LIST_AGENTS, Toolbox};
use sessions::steps::StepEnd;

const SESSION: &str = include_str!("../../../../conformance/fixtures/session.create.json");

fn session() -> Session {
    serde_json::from_str(SESSION).unwrap()
}

fn turn() -> Turn {
    Turn { thread: ThreadId::generate(), agent: "a".into(), scoped: true }
}

fn tool(name: &str) -> ModelTool {
    ModelTool { name: name.into(), description: "d".into(), input_schema: json!({"type": "object"}) }
}

fn reply(calls: &[&str]) -> ModelResponse {
    let mut content = vec![Block::text("on it")];
    let uses = calls.iter().enumerate().map(|(i, name)| Block::ToolUse {
        id: format!("toolu_{i}"),
        name: (*name).into(),
        input: json!({"result": "satisfied", "findings": []}),
    });
    content.extend(uses);
    ModelResponse {
        content,
        stop: StopKind::ToolUse,
        usage: ModelUsage::default(),
        thought: false,
        reasoning: None,
        cost: None,
    }
}

fn wire(events: &[Event]) -> Vec<Value> {
    events.iter().map(|e| serde_json::to_value(e).unwrap()).collect()
}

fn types(events: &[Value]) -> Vec<&str> {
    events.iter().map(|e| e["type"].as_str().unwrap()).collect()
}

/// `led` for `r`, with `tools`, grading `grading` when given.
fn lead(tools: &Toolbox, r: &ModelResponse, grading: Option<&grade::Outcome>) -> Vec<Value> {
    let (turn, start, session) = (turn(), EventId::generate(), session());
    let call = Call {
        turn: &turn,
        start: &start,
        tools,
        cloud: false,
        more: false,
        session: &session,
        log: &[],
        grading,
        show_thinking: false,
        continues: true,
        earlier: "",
    };
    wire(&led(&call, r).events)
}

/// A reply the output cap cut off after a signed thinking block, an unsigned
/// one, its text and a call.
fn cut() -> ModelResponse {
    ModelResponse {
        content: vec![
            Block::Thinking { thinking: String::new(), signature: "sig".into() },
            Block::text("rows 1-40"),
            Block::Thinking { thinking: String::new(), signature: String::new() },
            Block::ToolUse { id: "toolu_1".into(), name: "bash".into(), input: json!({"comm": ""}) },
        ],
        stop: StopKind::MaxTokens,
        thought: true,
        cost: Some(0.001),
        ..reply(&[])
    }
}

#[test]
fn a_cut_off_reply_keeps_what_it_finished_and_its_turn_goes_on() {
    let mut tools = Toolbox::default();
    tools.add(tool("bash"), Disposition::Allow { evaluation: None });
    let (turn, start, session) = (turn(), EventId::generate(), session());
    let call = |continues| Call {
        turn: &turn,
        start: &start,
        tools: &tools,
        cloud: true,
        more: false,
        session: &session,
        log: &[],
        grading: None,
        show_thinking: false,
        continues,
        earlier: "",
    };
    let out = led(&call(true), &cut());
    let events = wire(&out.events);
    assert_eq!(
        types(&events),
        ["agent.thinking", "agent.message", "span.model_request_end"],
        "no call it cut off"
    );
    assert_eq!((out.end, out.idle), (StepEnd::Again, None), "the next call continues it, no idle");
    let kept: Vec<&Value> = out.engine.iter().map(|(_, v)| v).collect();
    assert_eq!(kept[0]["thinking"].as_array().unwrap().len(), 1, "only the signed block goes back");
    assert_eq!(kept[1], &json!({"list_cost_nanos": 1_000_000, "continued": true}));

    let out = led(&call(false), &cut());
    assert_eq!((out.end, out.idle), (StepEnd::Done, None), "at the last continuation the step stops it");
    assert_eq!(out.engine[1].1, json!({"list_cost_nanos": 1_000_000}), "not continued");
}

#[test]
fn a_reply_s_calls_come_before_its_end_and_what_they_lead_to_after_it() {
    // Live's poll replay, 2026-11-11: the message, the call, then the reply's end.
    let mut tools = Toolbox::default();
    tools.add(tool("bash"), Disposition::Ask { evaluation: json!({"type": "always_ask"}) });
    tools.add(tool(LIST_AGENTS), Disposition::Delegate);
    let events = lead(&tools, &reply(&["bash", "nope", LIST_AGENTS]), None);
    assert_eq!(
        types(&events),
        [
            "agent.message",
            "agent.tool_use",
            "agent.tool_use",
            "agent.tool_use",
            "span.model_request_end",
            "agent.tool_result",
            "agent.tool_result"
        ]
    );
    assert_eq!(
        (events[1]["evaluated_permission"].clone(), events[1]["evaluation"].clone()),
        (json!("ask"), json!({"type": "always_ask"}))
    );
    assert_eq!(events[4]["model_usage"]["speed"], "standard");
    let answered: Vec<&Value> = events[5..].iter().map(|e| &e["tool_use_id"]).collect();
    assert_eq!(answered, [&events[2]["id"], &events[3]["id"]], "the unknown tool's, then the roster's");
    assert_eq!(events[5]["is_error"], true);
}

#[test]
fn a_grader_grades_in_its_reply_and_the_round_ends_after_the_call_with_live_s_explanation() {
    // Live, 2026-11-12: no verdict tool; the round's end carries the explanation.
    let defined = Event {
        processed_at: Some(Timestamp::now()),
        ..Event::new(EventPayload::User(UserEvent::DefineOutcome {
            description: "Write a poem.".into(),
            rubric: Rubric::Text { content: "### Rain\nAbout rain.".into() },
            max_iterations: None,
            outcome_id: Some(OutcomeId::generate()),
        }))
    };
    let outcome = active(&[defined]).unwrap();
    let grade =
        json!({"result": "satisfied", "criteria": [{"criterion": "Rain", "met": true, "finding": "It is."}]});
    let graded = ModelResponse {
        content: vec![Block::text(grade.to_string())],
        stop: StopKind::EndTurn,
        ..reply(&[])
    };
    let events = lead(&Toolbox::grader(), &graded, Some(&outcome));
    assert_eq!(types(&events), ["agent.message", "span.model_request_end", "span.outcome_evaluation_end"]);
    assert_eq!(events[2]["result"], "satisfied");
    assert_eq!(
        events[2]["explanation"],
        "An independent grader found all criteria met:\n\n- Rain (met): It is."
    );
}

#[test]
fn a_grade_continued_across_calls_is_read_whole() {
    let defined = Event {
        processed_at: Some(Timestamp::now()),
        ..Event::new(EventPayload::User(UserEvent::DefineOutcome {
            description: "Write a poem.".into(),
            rubric: Rubric::Text { content: "### Rain\nAbout rain.".into() },
            max_iterations: None,
            outcome_id: Some(OutcomeId::generate()),
        }))
    };
    let outcome = active(&[defined]).unwrap();
    let (turn, start, session, tools) = (turn(), EventId::generate(), session(), Toolbox::grader());
    let earlier = r#"{"result": "satisfied", "criteria": [{"criterion": "Rain", "#;
    let call = Call {
        turn: &turn,
        start: &start,
        tools: &tools,
        cloud: false,
        more: false,
        session: &session,
        log: &[],
        grading: Some(&outcome),
        show_thinking: false,
        continues: true,
        earlier,
    };
    let rest = ModelResponse {
        content: vec![Block::text(r#""met": true, "finding": "It is."}]}"#)],
        stop: StopKind::EndTurn,
        ..reply(&[])
    };
    let events = wire(&led(&call, &rest).events);
    assert_eq!(types(&events), ["agent.message", "span.model_request_end", "span.outcome_evaluation_end"]);
    assert_eq!(events[2]["result"], "satisfied");
}

#[test]
fn a_grader_stalls_after_three_calls_with_no_tool_call() {
    let (turn, start) = (turn(), EventId::generate());
    let end = || {
        turn.event(SpanEvent::ModelRequestEnd {
            model_request_start_id: start.clone(),
            is_error: false,
            model_usage: Default::default(),
        })
    };
    let call = || {
        turn.event(sessions::events::AgentEvent::ToolUse {
            name: "read".into(),
            input: json!({}),
            evaluated_permission: Some("allow".into()),
            evaluation: None,
        })
    };
    let mut log = vec![call(), end(), end(), end(), end()];
    assert!(!stalled(&log[..4], &turn.thread, &Kept::new()), "a call's tool call comes before its end");
    assert!(stalled(&log, &turn.thread, &Kept::new()));
    log.insert(3, call());
    assert!(!stalled(&log, &turn.thread, &Kept::new()));
    // A call the next one continues ended no turn.
    log.remove(3);
    let kept: Kept = [(log[2].id.clone(), json!({"continued": true}))].into_iter().collect();
    assert!(!stalled(&log, &turn.thread, &kept));
}

#[test]
fn a_reply_s_signed_thinking_is_kept_beside_its_agent_thinking() {
    let (turn, start, session) = (turn(), EventId::generate(), session());
    let thought = Block::Thinking { thinking: String::new(), signature: "sig".into() };
    let r = ModelResponse {
        content: vec![thought, Block::text("hi")],
        thought: true,
        stop: StopKind::EndTurn,
        ..reply(&[])
    };
    let tools = Toolbox::default();
    let call = Call {
        turn: &turn,
        start: &start,
        tools: &tools,
        cloud: false,
        more: false,
        session: &session,
        log: &[],
        grading: None,
        show_thinking: false,
        continues: true,
        earlier: "",
    };
    let out = led(&call, &r);
    let thinking = out
        .events
        .iter()
        .find(|e| matches!(e.payload, EventPayload::Agent(sessions::events::AgentEvent::Thinking { .. })))
        .unwrap();
    assert_eq!(
        out.engine,
        vec![(
            thinking.id.clone(),
            json!({"thinking": [{"type": "thinking", "thinking": "", "signature": "sig"}]})
        )]
    );
    assert!(
        serde_json::to_value(thinking).unwrap().get("content").is_none(),
        "live's agent.thinking carries no content"
    );
}

#[test]
fn a_summarized_reply_serves_its_thinking_on_agent_thinking() {
    // AGENTD_THINKING_DISPLAY=summarized: the summary each thinking block
    // carries, a paragraph each; a redacted block adds nothing, and the signed
    // blocks are still kept beside the event, unmodified.
    let (turn, start, session) = (turn(), EventId::generate(), session());
    let r = ModelResponse {
        content: vec![
            Block::Thinking { thinking: "Read page 3 first.".into(), signature: "a".into() },
            Block::RedactedThinking { data: "enc".into() },
            Block::Thinking { thinking: " Then cite it. ".into(), signature: "b".into() },
            Block::text("hi"),
        ],
        thought: true,
        stop: StopKind::EndTurn,
        ..reply(&[])
    };
    let tools = Toolbox::default();
    let call = |show_thinking| Call {
        turn: &turn,
        start: &start,
        tools: &tools,
        cloud: false,
        more: false,
        session: &session,
        log: &[],
        grading: None,
        show_thinking,
        continues: true,
        earlier: "",
    };
    let content = |show| {
        let out = led(&call(show), &r);
        let thinking = out
            .events
            .iter()
            .find(|e| matches!(e.payload, EventPayload::Agent(sessions::events::AgentEvent::Thinking { .. })))
            .cloned()
            .unwrap();
        assert_eq!(out.engine[0].1["thinking"].as_array().map(Vec::len), Some(3));
        serde_json::to_value(thinking).unwrap().get("content").cloned()
    };
    assert_eq!(content(true), Some(json!("Read page 3 first.\n\nThen cite it.")));
    assert_eq!(content(false), None, "live's agent.thinking carries no content");
}

#[test]
fn a_summarized_reply_with_no_readable_thinking_serves_no_content() {
    let (turn, start, session) = (turn(), EventId::generate(), session());
    let r = ModelResponse {
        content: vec![Block::Thinking { thinking: String::new(), signature: "a".into() }, Block::text("hi")],
        thought: true,
        stop: StopKind::EndTurn,
        ..reply(&[])
    };
    let tools = Toolbox::default();
    let call = Call {
        turn: &turn,
        start: &start,
        tools: &tools,
        cloud: false,
        more: false,
        session: &session,
        log: &[],
        grading: None,
        show_thinking: true,
        continues: true,
        earlier: "",
    };
    let out = led(&call, &r);
    let thinking = out
        .events
        .iter()
        .find(|e| matches!(e.payload, EventPayload::Agent(sessions::events::AgentEvent::Thinking { .. })))
        .unwrap();
    assert!(serde_json::to_value(thinking).unwrap().get("content").is_none());
}

#[test]
fn every_thread_with_work_is_due_and_each_thread_s_step_takes_only_its_own() {
    // Two delegates both await the model: the session's step starts both,
    // and each one's step reads its own conversation.
    use agents::types::{Multiagent, RosterMember};
    use sessions::events::{AgentEvent, SessionEvent};
    use shared::ContentBlock;
    let mut session = session();
    let member = |name: &str| {
        let mut a = session.agent.clone();
        a.config.name = name.into();
        RosterMember::Snapshot(Box::new(a))
    };
    let roster = vec![member("fast"), member("slow")];
    session.agent.config.multiagent = Some(Multiagent::Coordinator { agents: roster });
    let on = |thread: &ThreadId, payload: EventPayload| Event {
        processed_at: Some(Timestamp::now()),
        session_thread_id: Some(thread.clone()),
        ..Event::new(payload)
    };
    let message = |text: &str| AgentEvent::ThreadMessageReceived {
        content: vec![ContentBlock::text(text)],
        from_agent_name: "coord".into(),
        from_session_thread_id: ThreadId::generate(),
    };
    let (fast, slow) = (ThreadId::generate(), ThreadId::generate());
    let log = vec![
        on(&fast, SessionEvent::ThreadCreated { agent_name: "fast".into() }.into()),
        on(&slow, SessionEvent::ThreadCreated { agent_name: "slow".into() }.into()),
        on(&fast, message("go").into()),
        on(&slow, message("go").into()),
        on(&fast, SpanEvent::ModelRequestStart {}.into()),
        on(&fast, AgentEvent::Message { content: vec![ContentBlock::text("on it")] }.into()),
        on(&fast, message("more").into()),
    ];
    let (rubrics, kept) = (Default::default(), Default::default());
    let taken = super::take::take(&log, &session, false, &rubrics, &kept, None);
    assert!(taken.due.contains(&fast) && taken.due.contains(&slow), "{:?}", taken.due);
    let mine = super::take::take(&log, &session, false, &rubrics, &kept, Some(&slow));
    assert_eq!(mine.thread.id, slow);
    assert!(mine.taken.is_empty(), "only the session's step takes client events");
}

#[test]
fn a_thread_s_step_idles_only_its_thread_and_the_session_s_step_idles_the_session() {
    use sessions::events::StopReason;
    use sessions::steps::StepEnd;
    use sessions::types::SessionStatus;
    let led = || super::reply::Led {
        events: Vec::new(),
        end: StepEnd::Done,
        idle: Some(StopReason::RequiresAction { event_ids: Vec::new() }),
        evaluation: None,
        engine: Vec::new(),
    };
    let mut session = session();
    session.status = SessionStatus::Running;
    let thread = super::team::Thread::primary(&session);
    let turn = thread.turn();
    let r = reply(&[]);
    let mut out = led();
    let prior = super::reply::Prior { earlier: String::new(), kept: &Kept::new() };
    super::settle::settle(&mut out, &turn, &thread, &session, &[], &r, &prior);
    assert_eq!(types(&wire(&out.events)), ["session.thread_status_idle"]);
    let idle = super::settle::quiet(&mut session, &out.events).expect("no thread works");
    assert_eq!(session.status, SessionStatus::Idle, "with no thread at work, the session idles");
    assert_eq!(types(&wire(&idle)), ["session.usage", "session.status_idle"]);
}

#[test]
fn only_a_thread_s_own_new_events_keep_its_turn_going() {
    // A result for another thread's call that lands during this thread's
    // call must not keep this thread's turn from ending.
    use sessions::events::AgentEvent;
    use shared::ContentBlock;
    let session = session();
    let primary = super::team::Thread::primary(&session);
    let mut helper = primary.clone();
    (helper.id, helper.primary) = (ThreadId::generate(), false);
    let call = Event {
        session_thread_id: Some(helper.id.clone()),
        ..Event::new(
            AgentEvent::ToolUse {
                name: "bash".into(),
                input: json!({}),
                evaluated_permission: None,
                evaluation: None,
            }
            .into(),
        )
    };
    let result = Event {
        session_thread_id: Some(helper.id.clone()),
        ..Event::new(
            UserEvent::ToolResult { tool_use_id: call.id.clone(), content: Vec::new(), is_error: false }
                .into(),
        )
    };
    let read = vec![call];
    let later = vec![result];
    assert!(!super::status::arrived_for(&primary, &read, &later), "the helper's result is not the primary's");
    assert!(super::status::arrived_for(&helper, &read, &later));
    let message = Event::new(UserEvent::Message { content: vec![ContentBlock::text("more")] }.into());
    assert!(super::status::arrived_for(&primary, &read, std::slice::from_ref(&message)));
    assert!(!super::status::arrived_for(&helper, &read, &[message]));
}

#[test]
fn an_interrupted_delegate_resumes_on_the_answer_to_its_earlier_call() {
    // The helper's custom call came before the interrupt; its answer arrives
    // after the helper idled, and matches the call over the whole log.
    use sessions::events::{AgentEvent, SessionEvent, StopReason};
    let session = session();
    let primary = super::team::Thread::primary(&session);
    let mut helper = primary.clone();
    (helper.id, helper.primary) = (ThreadId::generate(), false);
    let on = |payload: EventPayload| Event {
        processed_at: Some(Timestamp::now()),
        session_thread_id: Some(helper.id.clone()),
        ..Event::new(payload)
    };
    let call = on(AgentEvent::CustomToolUse { name: "lookup".into(), input: json!({}) }.into());
    let interrupt =
        Event { processed_at: Some(Timestamp::now()), ..Event::new(UserEvent::Interrupt {}.into()) };
    let idle = on(SessionEvent::ThreadStatusIdle {
        agent_name: "helper".into(),
        stop_reason: StopReason::EndTurn {},
        stop_details: None,
    }
    .into());
    let mut log = vec![call.clone(), interrupt, idle];
    assert!(super::status::held(&log, &helper), "idle since the interrupt, with nothing new for it");
    let answer = UserEvent::CustomToolResult {
        custom_tool_use_id: call.id.clone(),
        content: Vec::new(),
        is_error: false,
    };
    log.push(on(answer.into()));
    assert!(!super::status::held(&log, &helper), "the answer to its call resumes it");
}

#[test]
fn an_interrupt_from_an_earlier_turn_does_not_hold_a_thread_that_ended_a_new_one() {
    // A needs_revision verdict after a later turn must still start a revision.
    use sessions::events::{SessionEvent, StopReason};
    let session = session();
    let primary = super::team::Thread::primary(&session);
    let at = |payload: EventPayload, thread: bool| Event {
        processed_at: Some(Timestamp::now()),
        session_thread_id: thread.then(|| primary.id.clone()),
        ..Event::new(payload)
    };
    let interrupt = || at(UserEvent::Interrupt {}.into(), false);
    let running = || at(SessionEvent::ThreadStatusRunning { agent_name: "a".into() }.into(), true);
    let idle = || {
        let stop = SessionEvent::ThreadStatusIdle {
            agent_name: "a".into(),
            stop_reason: StopReason::EndTurn {},
            stop_details: None,
        };
        at(stop.into(), true)
    };
    let earlier = vec![interrupt(), running(), idle()];
    assert!(!super::status::held(&earlier, &primary), "the interrupt came before this turn");
    let during = vec![running(), interrupt(), idle()];
    assert!(super::status::held(&during, &primary), "the interrupt cut this turn");
}

#[test]
fn a_turn_an_interrupt_ended_starts_no_grading_round() {
    use sessions::events::{AgentEvent, SessionEvent, StopReason};
    let session = session();
    let primary = super::team::Thread::primary(&session);
    let done = |payload: EventPayload, thread: Option<&ThreadId>| Event {
        processed_at: Some(Timestamp::now()),
        session_thread_id: thread.cloned(),
        ..Event::new(payload)
    };
    let mine = Some(&primary.id);
    let turn = |log: &mut Vec<Event>| {
        log.push(done(SessionEvent::ThreadStatusRunning { agent_name: "a".into() }.into(), mine));
        log.push(done(AgentEvent::Message { content: vec![] }.into(), None));
    };
    let ended = || {
        done(
            SessionEvent::ThreadStatusIdle {
                agent_name: "a".into(),
                stop_reason: StopReason::EndTurn {},
                stop_details: None,
            }
            .into(),
            mine,
        )
    };
    let outcome = UserEvent::DefineOutcome {
        description: "Write a poem.".into(),
        rubric: Rubric::Text { content: "### Rain\nAbout rain.".into() },
        max_iterations: None,
        outcome_id: Some(OutcomeId::generate()),
    };
    let mut log = vec![done(outcome.into(), None)];
    turn(&mut log);
    log.push(done(UserEvent::Interrupt {}.into(), None));
    log.push(ended());
    assert!(super::settle::round(&session, &log).is_none(), "the interrupt ended the turn");
    turn(&mut log);
    log.push(ended());
    assert!(super::settle::round(&session, &log).is_some(), "the next turn's reply is graded");
}

#[test]
fn a_summarized_reply_serves_an_openai_compatible_model_s_reasoning() {
    // An OpenAI-compatible reply has no thinking blocks; its reasoning text is
    // served under the same AGENTD_THINKING_DISPLAY=summarized, and nothing is
    // kept beside the event.
    let (turn, start, session) = (turn(), EventId::generate(), session());
    let r = ModelResponse {
        content: vec![Block::text("hi")],
        thought: true,
        reasoning: Some("Check page 3.".into()),
        stop: StopKind::EndTurn,
        ..reply(&[])
    };
    let tools = Toolbox::default();
    let call = |show_thinking| Call {
        turn: &turn,
        start: &start,
        tools: &tools,
        cloud: false,
        more: false,
        session: &session,
        log: &[],
        grading: None,
        show_thinking,
        continues: true,
        earlier: "",
    };
    let content = |show| {
        let out = led(&call(show), &r);
        assert!(out.engine.is_empty());
        let thinking = out
            .events
            .iter()
            .find(|e| matches!(e.payload, EventPayload::Agent(sessions::events::AgentEvent::Thinking { .. })))
            .cloned()
            .unwrap();
        serde_json::to_value(thinking).unwrap().get("content").cloned()
    };
    assert_eq!(content(true), Some(json!("Check page 3.")));
    assert_eq!(content(false), None, "live's agent.thinking carries no content");
}

#[test]
fn a_thread_s_step_records_the_inputs_its_prompt_reads_since_its_last_call() {
    use agents::types::{Multiagent, RosterMember};
    use sessions::events::{AgentEvent, SessionEvent};
    use shared::ContentBlock;
    let mut session = session();
    let mut member = session.agent.clone();
    member.config.name = "worker".into();
    session.agent.config.multiagent =
        Some(Multiagent::Coordinator { agents: vec![RosterMember::Snapshot(Box::new(member))] });
    let thread = ThreadId::generate();
    let on = |payload: EventPayload| Event {
        processed_at: Some(Timestamp::now()),
        session_thread_id: Some(thread.clone()),
        ..Event::new(payload)
    };
    let message = |text: &str| AgentEvent::ThreadMessageReceived {
        content: vec![ContentBlock::text(text)],
        from_agent_name: "coord".into(),
        from_session_thread_id: ThreadId::generate(),
    };
    let more = on(message("more").into());
    let log = vec![
        on(SessionEvent::ThreadCreated { agent_name: "worker".into() }.into()),
        on(message("go").into()),
        on(SpanEvent::ModelRequestStart {}.into()),
        on(AgentEvent::Message { content: vec![ContentBlock::text("on it")] }.into()),
        more.clone(),
    ];
    let (rubrics, kept) = (Default::default(), Default::default());
    let step = super::take::take(&log, &session, false, &rubrics, &kept, Some(&thread));
    assert_eq!(step.thread.id, thread);
    assert_eq!(
        step.took,
        std::slice::from_ref(&more.id),
        "the report after its last call, and nothing before it"
    );
    assert_eq!(crate::turn::sent::beside(&step.took), json!({"took": [more.id]}));
}

#[test]
fn a_continued_reply_with_a_compaction_inside_reads_its_thread_whole() {
    use crate::turn::compact::checkpoint;
    use crate::turn::history::continued_text;
    use sessions::events::AgentEvent;
    let turn = turn();
    let said = |t: &str| turn.event(AgentEvent::Message { content: vec![shared::ContentBlock::text(t)] });
    let mut kept = Kept::new();
    let mut call = |text: &str| {
        let start = turn.event(SpanEvent::ModelRequestStart {});
        let end = turn.event(SpanEvent::ModelRequestEnd {
            model_request_start_id: start.id.clone(),
            is_error: false,
            model_usage: Default::default(),
        });
        kept.insert(end.id.clone(), json!({"continued": true}));
        [start, said(text), end]
    };
    let mut events: Vec<Event> = ["A", "B", "C"].iter().flat_map(|t| call(t)).collect();
    let compaction = turn.event(SpanEvent::ModelRequestStart {});
    kept.insert(compaction.id.clone(), checkpoint::attempt());
    let compaction_end = turn.event(SpanEvent::ModelRequestEnd {
        model_request_start_id: compaction.id.clone(),
        is_error: false,
        model_usage: Default::default(),
    });
    events.extend([compaction, compaction_end, turn.event(AgentEvent::ThreadContextCompacted {})]);
    let read = |from: usize| -> sessions::store::EngineEvents {
        events[from..].iter().map(|e| (e.clone(), kept.get(&e.id).cloned())).collect()
    };
    // The checkpoint covers the first call: the limited read starts at its end.
    let limited = read(2);
    assert!(super::read::continued_across_compaction(&limited, Some(&turn.thread)), "the step reads whole");
    let text = |r: &sessions::store::EngineEvents| {
        continued_text(&r.iter().map(|(e, _)| e).collect::<Vec<_>>(), &kept)
    };
    assert_eq!(text(&limited), "BC", "the limited read lacks the first chunk");
    assert_eq!(text(&read(0)), "ABC", "the whole read keeps the delegate's reply whole");
}
