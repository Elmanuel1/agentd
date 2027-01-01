//! A server's answer, read from a JSON body or from the event stream that carries it.

use serde_json::Value;

/// A server's answer to one request.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Answer {
    /// `result`, when it succeeded.
    pub result: Option<Value>,
    /// The JSON-RPC `error`, when it failed.
    pub error: Option<Value>,
    /// The server sent `notifications/tools/list_changed` with it (MC-16).
    pub list_changed: bool,
}

/// The answer to request `id` in `text`; `None` when nothing in it answers that request.
pub(super) fn answer(id: u64, streamed: bool, text: &str) -> Option<Answer> {
    let messages = match streamed {
        true => events(text),
        false => match serde_json::from_str::<Value>(text) {
            Ok(Value::Array(all)) => all,
            Ok(one) => vec![one],
            Err(_) => Vec::new(),
        },
    };
    let mut answer = Answer::default();
    let mut answered = false;
    for m in messages {
        if m.get("method").and_then(Value::as_str) == Some("notifications/tools/list_changed") {
            answer.list_changed = true;
        }
        if m.get("id").and_then(Value::as_u64) == Some(id) {
            answered = true;
            answer.result = m.get("result").cloned();
            answer.error = m.get("error").cloned();
        }
    }
    answered.then_some(answer)
}

/// The JSON messages of an event stream's `data` fields.
fn events(text: &str) -> Vec<Value> {
    text.split("\n\n")
        .flat_map(|chunk| chunk.split("\r\n\r\n"))
        .filter_map(|event| {
            let data: Vec<&str> = event
                .lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .map(|d| d.strip_prefix(' ').unwrap_or(d))
                .collect();
            (!data.is_empty()).then(|| serde_json::from_str(&data.join("\n")).ok()).flatten()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_stream_yields_each_data_message() {
        let text = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/tools/list_changed\"}\n\n\
                    id: 2\ndata: {\"jsonrpc\":\"2.0\",\n data: \"id\":1,\"result\":{}}\n\n";
        let got = events(text);
        assert_eq!(got.len(), 1, "a data line that does not start the field is not one");
        assert_eq!(got[0]["method"], "notifications/tools/list_changed");
        let split = "data: {\"jsonrpc\":\"2.0\",\ndata: \"id\":1,\"result\":{}}\n\n";
        assert_eq!(events(split)[0]["id"], 1);
    }
}
