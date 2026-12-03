//! A Debezium event's value as a [`Change`].

use base64::Engine as _;
use serde_json::Value;

use super::{Change, ChangeOp, Position};
use crate::Timestamp;

impl Change {
    /// A Debezium event's value (`{op, before, after, source}` or
    /// `{op, message, source}`, or the same inside a `payload` envelope);
    /// `None` for anything else, such as a tombstone or a heartbeat.
    pub fn from_debezium(value: &Value) -> Option<Self> {
        let event = value.get("payload").filter(|p| p.is_object()).unwrap_or(value);
        let op = match event.get("op")?.as_str()? {
            "c" | "r" => ChangeOp::Insert,
            "u" => ChangeOp::Update,
            "d" => ChangeOp::Delete,
            "m" => ChangeOp::Message,
            _ => return None,
        };
        let position = event.get("source").and_then(|source| {
            let committed_at = chrono::DateTime::from_timestamp_millis(source.get("ts_ms")?.as_i64()?)?;
            Some(Position {
                lsn: source.get("lsn")?.as_u64()?,
                tx_id: source.get("txId").and_then(Value::as_i64),
                committed_at: Timestamp::from_datetime(committed_at),
            })
        });
        if op == ChangeOp::Message {
            let message = event.get("message")?;
            let prefix = message.get("prefix")?.as_str()?.to_owned();
            let content = message.get("content")?.as_str()?;
            let bytes = base64::engine::general_purpose::STANDARD.decode(content).ok()?;
            let after = match serde_json::from_slice(&bytes) {
                Ok(json) => json,
                Err(_) => Value::String(String::from_utf8_lossy(&bytes).into_owned()),
            };
            return Some(Self { table: prefix, op, position, before: None, after: Some(after) });
        }
        let row = |k: &str| event.get(k).filter(|v| !v.is_null()).cloned();
        let table = event.get("source")?.get("table")?.as_str()?.to_owned();
        Some(Self { table, op, position, before: row("before"), after: row("after") })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_debezium_event_reads_with_or_without_its_schema_envelope() {
        let source = json!({"table": "sessions", "lsn": 24023128, "txId": 771, "ts_ms": 1763290000123_i64});
        let event = json!({"op": "d", "before": {"id": 1}, "after": null, "source": source});
        let at = Timestamp::from_datetime(chrono::DateTime::from_timestamp_millis(1763290000123).unwrap());
        let change = Change {
            table: "sessions".into(),
            op: ChangeOp::Delete,
            position: Some(Position { lsn: 24023128, tx_id: Some(771), committed_at: at }),
            before: Some(json!({"id": 1})),
            after: None,
        };
        assert_eq!(Change::from_debezium(&event), Some(change.clone()));
        assert_eq!(Change::from_debezium(&json!({"schema": {}, "payload": event})), Some(change));
        assert_eq!(Change::from_debezium(&json!("default")), None, "a tombstone");
    }

    #[test]
    fn a_logical_message_decodes_its_base64_content() {
        let content = base64::engine::general_purpose::STANDARD.encode(br#"{"table":"vaults"}"#);
        let event = json!({
            "op": "m",
            "source": {"table": "", "lsn": 7, "txId": 9, "ts_ms": 1},
            "message": {"prefix": "agentd-history", "content": content},
        });
        let at = Timestamp::from_datetime(chrono::DateTime::from_timestamp_millis(1).unwrap());
        let expected = Change {
            table: "agentd-history".into(),
            op: ChangeOp::Message,
            position: Some(Position { lsn: 7, tx_id: Some(9), committed_at: at }),
            before: None,
            after: Some(json!({"table": "vaults"})),
        };
        assert_eq!(Change::from_debezium(&event), Some(expected));
        let text = base64::engine::general_purpose::STANDARD.encode(b"2026-11-16 10:00:00+00");
        let other = json!({"op": "m", "message": {"prefix": "agentd-heartbeat", "content": text}});
        let expected = Change {
            table: "agentd-heartbeat".into(),
            op: ChangeOp::Message,
            position: None,
            before: None,
            after: Some(json!("2026-11-16 10:00:00+00")),
        };
        assert_eq!(Change::from_debezium(&other), Some(expected));
    }

    #[test]
    fn a_heartbeat_is_not_a_change() {
        assert_eq!(Change::from_debezium(&json!({"ts_ms": 1763290000123_i64})), None);
    }
}
