//! Every scenario of `.specs/user-profiles/test-scenarios.md` that a create or
//! update body alone decides.

use std::collections::BTreeMap;

use test_support::{Scenario, user_profile_scenarios};

use super::*;

const ALL_SET: &str = r#"{
    "name": "Ada",
    "access_type": "passthrough",
    "external_user_details": {
        "account_status": "suspended", "country": "NG", "email_hash": "e0", "entity_type": "individual",
        "name_hash": "n0", "onboarded_at": "2019-05-06T07:08:09.000000Z", "reference_id": "r0"
    },
    "metadata": {"plan": "pro"}
}"#;

/// The profile an update changes.
fn stored(row: &Scenario) -> UserProfile {
    let body = if row["stored"] == "all-set" { ALL_SET } else { "{}" };
    created(serde_json::from_str(body).unwrap()).unwrap()
}

/// What the scenario's create, or its update of `stored`, answers. A body that
/// does not parse is a `400` before the profile is asked.
fn sent(row: &Scenario, stored: UserProfile, body: &Value) -> Result<UserProfile, ApiError> {
    let unread = |e: serde_json::Error| ApiError::invalid_request(e.to_string());
    match row["op"] {
        "create" => UserProfile::new(serde_json::from_value(body.clone()).map_err(unread)?, now()),
        "update" => {
            let req: UpdateUserProfileRequest = serde_json::from_value(body.clone()).map_err(unread)?;
            stored.updated(req.checked(now())?)
        }
        op => panic!("{op}"),
    }
}

/// The fields a scenario of UP-3 or UP-4 breaks: a value outside its limits, or an update's `null` for
/// a detail. A refusal names one of them.
fn limited(row: &Scenario) -> Vec<&'static str> {
    let text: &[&str] = &["empty", "256-chars", "null-char"];
    let limits: [(&str, &[&str], &'static str); 8] = [
        ("name", text, "name"),
        ("text", text, row.get("text-field").copied().unwrap_or_default()),
        ("access", &["other"], "access_type"),
        ("body", &["null-details"], "external_user_details"),
        ("country", &["lower-case", "three-letters", "not-ascii"], "country"),
        ("account", &["other"], "account_status"),
        ("entity", &["other"], "entity_type"),
        ("onboarded", &["61s-ahead", "before-year-0", "not-a-time"], "onboarded_at"),
    ];
    if row["ID"].starts_with("metadata-") {
        return vec!["metadata"];
    }
    let details = ["text", "country", "account", "entity", "onboarded"];
    let breaks = |column: &str, values: &[&str]| {
        let null = row["op"] == "update" && details.contains(&column);
        row.get(column).is_some_and(|v| values.contains(v) || (null && *v == "null"))
    };
    limits.iter().filter(|(column, values, _)| breaks(column, values)).map(|found| found.2).collect()
}

/// The profile the scenario ends with; `None` when it is refused as it expects.
fn answered(row: &Scenario, stored: UserProfile, body: &Value) -> Option<UserProfile> {
    let answer = sent(row, stored, body);
    if row["Expect"].starts_with("`400`") {
        let refused = answer.expect_err(row["ID"]);
        assert_eq!((refused.status, refused.error_type), (400, ErrorType::InvalidRequest), "{}", row["ID"]);
        if row["Expect"].contains("naming the field") {
            assert!(
                limited(row).iter().any(|field| refused.message.contains(field)),
                "{}: {}",
                row["ID"],
                refused.message
            );
        }
        return None;
    }
    Some(answer.unwrap_or_else(|e| panic!("{}: {}", row["ID"], e.message)))
}

fn wire(profile: UserProfile) -> Value {
    serde_json::to_value(UserProfileResponse::from(profile)).unwrap()
}

/// A text of the named kind; `None` when it is not sent.
fn text(kind: &str) -> Option<Value> {
    Some(match kind {
        "absent" => return None,
        "null" => Value::Null,
        "1-char" => json!("é"),
        "255-chars" => json!("é".repeat(255)),
        "empty" => json!(""),
        "256-chars" => json!("a".repeat(256)),
        "null-char" => json!("a\u{0}b"),
        other => panic!("{other}"),
    })
}

#[test]
fn fields_scenarios() {
    let rows = user_profile_scenarios("fields");
    assert_eq!(rows.len(), 480);
    for row in rows {
        let mut body = json!({});
        if let Some(name) = text(row["name"]) {
            body["name"] = name;
        }
        match row["access"] {
            "absent" => {}
            "null" => body["access_type"] = Value::Null,
            value => body["access_type"] = json!(value),
        }
        match row["body"] {
            "known-fields" => {}
            "unknown-field" => body["external_id"] = json!("x"),
            "enforcement-status" => body["enforcement_status"] = json!("unrestricted"),
            "enforcement-actions" => body["enforcement_actions"] = json!([]),
            "programs" => body["programs"] = json!({}),
            "null-details" => body["external_user_details"] = Value::Null,
            "null-metadata" => body["metadata"] = Value::Null,
            other => panic!("{other}"),
        }
        let before = stored(&row);
        let mut expected = wire(before.clone());
        let Some(profile) = answered(&row, before, &body) else { continue };
        expected["id"] = json!(profile.id);
        for field in ["name", "access_type"] {
            if let Some(value) = body.get(field).filter(|v| !v.is_null()) {
                expected[field] = value.clone();
            }
        }
        assert_eq!(wire(profile), expected, "{}", row["ID"]);
    }
}

#[test]
fn details_scenarios() {
    let rows = user_profile_scenarios("details");
    assert_eq!(rows.len(), 7860);
    for row in rows {
        let mut details = json!({});
        if let Some(value) = text(row["text"]) {
            details[row["text-field"]] = value;
        }
        for (column, field) in [
            ("country", "country"),
            ("account", "account_status"),
            ("entity", "entity_type"),
            ("onboarded", "onboarded_at"),
        ] {
            details[field] = match row[column] {
                "absent" => continue,
                "null" => Value::Null,
                "upper-case" => json!("CA"),
                "lower-case" => json!("ca"),
                "three-letters" => json!("CAN"),
                "not-ascii" => json!("ÉÉ"),
                "past" => json!("2020-01-02T03:04:05.000000Z"),
                "60s-ahead" => json!("2026-12-29T10:01:00.000000Z"),
                "61s-ahead" => json!("2026-12-29T10:01:01.000000Z"),
                "before-year-0" => json!("0000-01-01T00:00:00+23:59"),
                "not-a-time" => json!("yesterday"),
                value => json!(value),
            };
        }
        let before = stored(&row);
        let mut expected = wire(before.clone());
        let Some(profile) = answered(&row, before, &json!({"external_user_details": details})) else {
            continue;
        };
        expected["id"] = json!(profile.id);
        for (field, value) in details.as_object().unwrap() {
            expected["external_user_details"][field] = value.clone();
        }
        assert_eq!(wire(profile), expected, "{}", row["ID"]);
    }
}

#[test]
fn metadata_scenarios() {
    let rows = user_profile_scenarios("metadata");
    assert_eq!(rows.len(), 118);
    for row in rows {
        let count = |cell: &str| cell.trim_end_matches("-keys").parse::<usize>().unwrap();
        let kept: BTreeMap<String, Value> =
            (0..count(row["stored"])).map(|i| (format!("s{i}"), json!("old"))).collect();
        let value = match row["value-size"] {
            "512-chars" => json!("é".repeat(512)),
            "513-chars" => json!("a".repeat(513)),
            "null-char" => json!("a\u{0}b"),
            "null" => Value::Null,
            other => panic!("{other}"),
        };
        let key = match row["key-size"] {
            "64-chars" => "é".repeat(64),
            "65-chars" => "k".repeat(65),
            "null-char" => "a\u{0}b".to_owned(),
            other => panic!("{other}"),
        };
        let added = count(row["new-keys"]);
        let mut change: BTreeMap<String, Value> =
            (1..added).map(|i| (format!("n{i}"), json!("new"))).collect();
        if added > 0 {
            change.insert(key, value.clone());
        }
        match row["same-key"] {
            "not-sent" => {}
            "replaced" => drop(change.insert("s0".into(), value)),
            "deleted" => drop(change.insert("s0".into(), json!(""))),
            other => panic!("{other}"),
        }
        let before = created(json!({"metadata": kept})).unwrap();
        let Some(profile) = answered(&row, before, &json!({"metadata": change})) else { continue };
        let mut expected = kept;
        expected.extend(change);
        expected.retain(|_, value| value != "");
        assert_eq!(serde_json::to_value(&profile.metadata).unwrap(), json!(expected), "{}", row["ID"]);
    }
}
