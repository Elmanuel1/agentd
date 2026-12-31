//! Assembling a conversation step by step: each step's assistant message,
//! then the user-side inputs that followed it, tool results first.

use std::collections::{HashMap, HashSet};

use super::Unanswered;
use crate::model::{Block, Message, Role};

/// What the model reads for an input with no text.
const NO_TEXT: &str = "(no text)";

/// What a thread's log says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct History {
    /// The conversation.
    pub messages: Vec<Message>,
    /// Tool calls awaiting the client, oldest first.
    pub unanswered: Vec<Unanswered>,
    /// Tool calls an interrupt left with no result before the client sent
    /// more: the conversation reads them as interrupted.
    pub lapsed: Vec<Unanswered>,
    /// The client interrupted the turn and has sent nothing since.
    pub halted: bool,
}

impl History {
    /// Whether the conversation ends on input the model has not answered.
    pub fn awaits_model(&self) -> bool {
        !self.halted
            && self.unanswered.is_empty()
            && self.messages.last().is_some_and(|m| m.role == Role::User)
    }
}

#[derive(Default)]
pub(super) struct Builder {
    pub(super) messages: Vec<Message>,
    pub(super) assistant: Vec<Block>,
    pub(super) results: Vec<Block>,
    pub(super) texts: Vec<Block>,
    pub(super) calls: Vec<(String, String, serde_json::Value)>,
    pub(super) answered: HashSet<String>,
    pub(super) owed: HashSet<String>,
    pub(super) custom: HashSet<String>,
    pub(super) mcp: HashMap<String, String>,
    pub(super) halted: bool,
    /// The client sent more after an interrupt, so the step's open calls are over.
    resumed: bool,
}

impl Builder {
    pub(super) fn call(&mut self, id: String, name: &str, input: &serde_json::Value) {
        self.assistant.push(Block::ToolUse { id: id.clone(), name: name.to_owned(), input: input.clone() });
        self.calls.push((id, name.to_owned(), input.clone()));
    }

    pub(super) fn result(&mut self, id: String, content: String, is_error: bool) {
        if self.answered.insert(id.clone()) {
            self.results.push(Block::ToolResult { tool_use_id: id, content, is_error });
        }
    }

    /// The Messages API refuses an empty text block, so an input with no
    /// text (an image only, say) still reaches the model, as `(no text)`.
    pub(super) fn text(&mut self, text: String) {
        let text = Some(text).filter(|t| !t.is_empty()).unwrap_or_else(|| NO_TEXT.to_owned());
        self.texts.push(Block::Text { text });
    }

    /// The client sent more: an interrupted turn is over.
    pub(super) fn resume(&mut self) {
        self.resumed |= std::mem::take(&mut self.halted);
    }

    /// Close the current step: its assistant message, then the user-side
    /// inputs that followed it.
    pub(super) fn step(&mut self) {
        self.close();
        self.flush();
        self.resumed = false;
    }

    /// Answer the calls of the current step that have no result.
    fn close(&mut self) {
        let unanswered: Vec<String> = self
            .calls
            .iter()
            .filter(|(id, ..)| !self.answered.contains(id))
            .map(|(id, ..)| id.clone())
            .collect();
        for id in unanswered {
            self.result(id, "The tool did not run: the turn was interrupted.".into(), true);
        }
    }

    fn flush(&mut self) {
        if !self.assistant.is_empty() {
            self.messages
                .push(Message { role: Role::Assistant, content: std::mem::take(&mut self.assistant) });
        }
        let mut user = std::mem::take(&mut self.results);
        user.append(&mut self.texts);
        if !user.is_empty() {
            self.messages.push(Message { role: Role::User, content: user });
        }
        self.calls.clear();
    }

    /// The conversation so far. A call of the last step with no result yet
    /// is waiting: on the client (a confirmation or a custom tool) or on the
    /// session's worker (a built-in tool), so the model is not called. Nothing
    /// waits once the client sent more after an interrupt.
    pub(super) fn finish(mut self) -> History {
        let open: Vec<Unanswered> = self
            .calls
            .iter()
            .filter(|(id, ..)| !self.answered.contains(id))
            .map(|(id, name, input)| Unanswered {
                id: id.clone(),
                name: name.clone(),
                input: input.clone(),
                custom: self.custom.contains(id),
                asked: self.owed.contains(id),
                mcp: self.mcp.get(id).cloned(),
            })
            .collect();
        let (unanswered, lapsed) = match self.resumed {
            true => (Vec::new(), open),
            false => (open, Vec::new()),
        };
        if self.resumed {
            self.close();
        }
        self.flush();
        History { messages: self.messages, unanswered, lapsed, halted: self.halted }
    }
}
