/// Postgres `jsonb` cannot hold U+0000 and refuses the whole insert, so a tool
/// result that printed a NUL byte would fail its session. Each NUL becomes U+FFFD.
pub(crate) fn replace_nul(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::String(s) if s.contains('\0') => *s = s.replace('\0', "\u{FFFD}"),
        serde_json::Value::Array(items) => items.iter_mut().for_each(replace_nul),
        serde_json::Value::Object(map) => {
            if map.keys().any(|k| k.contains('\0')) {
                *map =
                    std::mem::take(map).into_iter().map(|(k, v)| (k.replace('\0', "\u{FFFD}"), v)).collect();
            }
            map.values_mut().for_each(replace_nul);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nul_characters_become_the_replacement_character_at_any_depth() {
        let mut doc = json!({"type": "user.tool_result", "content": [{"text": "a\0b"}], "k\0": 1});
        replace_nul(&mut doc);
        assert_eq!(
            doc,
            json!({"type": "user.tool_result", "content": [{"text": "a\u{FFFD}b"}], "k\u{FFFD}": 1})
        );
    }

    #[test]
    fn a_doc_without_nul_characters_is_unchanged() {
        let mut doc = json!({"type": "agent.message", "n": 3, "ok": true, "x": null});
        let before = doc.clone();
        replace_nul(&mut doc);
        assert_eq!(doc, before);
    }
}
