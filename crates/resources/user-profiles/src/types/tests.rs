use serde_json::{Value, json};
use shared::ErrorType;

use super::*;

mod scenarios;

fn now() -> Timestamp {
    serde_json::from_value(json!("2026-12-29T10:00:00.000000Z")).unwrap()
}

fn created(body: Value) -> Result<UserProfile, ApiError> {
    UserProfile::new(serde_json::from_value(body).unwrap(), now())
}

fn updated(profile: UserProfile, body: Value) -> Result<UserProfile, ApiError> {
    let req: UpdateUserProfileRequest = serde_json::from_value(body).unwrap();
    profile.updated(req.checked(now())?)
}

#[test]
fn a_profile_made_with_nothing_has_every_field_on_the_wire() {
    // UP-1, UP-2.
    let profile = created(json!({})).unwrap();
    let id = profile.id.as_str().to_owned();
    assert!(id.starts_with("uprof_"), "{id}");
    assert_eq!(
        serde_json::to_value(UserProfileResponse::from(profile)).unwrap(),
        json!({
            "type": "user_profile",
            "id": id,
            "access_type": "application",
            "created_at": "2026-12-29T10:00:00.000000Z",
            "updated_at": "2026-12-29T10:00:00.000000Z",
            "enforcement_actions": [],
            "enforcement_status": "unrestricted",
            "external_user_details": {
                "account_status": null, "country": null, "email_hash": null, "entity_type": null,
                "name_hash": null, "onboarded_at": null, "reference_id": null,
            },
            "metadata": {},
            "name": null,
            "programs": {"cyber": null, "efs": null},
        })
    );
}

#[test]
fn a_value_outside_live_s_limits_is_refused_and_names_its_field() {
    // UP-3.
    let long = "a".repeat(256);
    let many: serde_json::Map<String, Value> = (0..17).map(|i| (format!("k{i}"), json!("v"))).collect();
    for (body, field) in [
        (json!({"name": ""}), "name"),
        (json!({"name": long}), "name"),
        (json!({"name": "a\u{0}b"}), "name"),
        (json!({"external_user_details": {"email_hash": ""}}), "email_hash"),
        (json!({"external_user_details": {"name_hash": long}}), "name_hash"),
        (json!({"external_user_details": {"reference_id": long}}), "reference_id"),
        (json!({"external_user_details": {"country": "us"}}), "country"),
        (json!({"external_user_details": {"country": "USA"}}), "country"),
        (json!({"external_user_details": {"onboarded_at": "2026-12-29T10:01:01Z"}}), "onboarded_at"),
        (json!({"external_user_details": {"onboarded_at": "yesterday"}}), "onboarded_at"),
        (json!({"external_user_details": {"onboarded_at": "0000-01-01T00:00:00+23:59"}}), "onboarded_at"),
        (json!({"external_user_details": {"account_status": "x"}}), "account_status"),
        (json!({"external_user_details": {"entity_type": "x"}}), "entity_type"),
        (json!({"access_type": "x"}), "access_type"),
        (json!({"metadata": {"k": ""}}), "metadata"),
        (json!({"metadata": {"k": "a\u{0}"}}), "metadata"),
        (json!({"metadata": many}), "metadata"),
    ] {
        let refused = created(body.clone()).unwrap_err();
        assert_eq!(refused.status, 400, "{body}");
        assert!(refused.message.contains(field), "{field}: {}", refused.message);
    }
    let edge =
        json!({"name": "a".repeat(255), "external_user_details": {"onboarded_at": "2026-12-29T10:01:00Z"}});
    assert!(created(edge).is_ok(), "the limits themselves are allowed");
}

#[test]
fn a_field_agentd_sets_or_does_not_know_is_refused() {
    // UP-4.
    for field in ["enforcement_status", "enforcement_actions", "programs", "external_id"] {
        let body = json!({ field: "x" });
        assert!(serde_json::from_value::<CreateUserProfileRequest>(body.clone()).is_err(), "create {field}");
        assert!(serde_json::from_value::<UpdateUserProfileRequest>(body).is_err(), "update {field}");
    }
    let cleared_key = json!({"metadata": {"k": null}});
    assert!(serde_json::from_value::<CreateUserProfileRequest>(cleared_key.clone()).is_err());
    assert!(serde_json::from_value::<UpdateUserProfileRequest>(cleared_key).is_err());
    let nested = json!({"external_user_details": {"email": "x"}});
    assert!(serde_json::from_value::<CreateUserProfileRequest>(nested).is_err());
}

#[test]
fn a_create_reads_null_as_not_sent() {
    // UP-1.
    let wire = |body: Value| {
        let mut wire = serde_json::to_value(UserProfileResponse::from(created(body).unwrap())).unwrap();
        wire["id"] = Value::Null;
        wire
    };
    let details = json!({
        "account_status": null, "country": null, "email_hash": null, "entity_type": null,
        "name_hash": null, "onboarded_at": null, "reference_id": null,
    });
    for body in [
        json!({"access_type": null, "external_user_details": null, "metadata": null, "name": null}),
        json!({ "external_user_details": details }),
    ] {
        assert_eq!(wire(body.clone()), wire(json!({})), "{body}");
    }
}

#[test]
fn an_update_refuses_null_for_a_detail_and_reads_it_as_not_sent_elsewhere() {
    // UP-4, UP-6.
    let body = json!({
        "name": "Ada", "access_type": "passthrough", "metadata": {"plan": "pro"},
        "external_user_details": {"country": "US"},
    });
    let profile = created(body).unwrap();
    for (body, field) in [
        (json!({"external_user_details": null}), "external_user_details"),
        (json!({"external_user_details": {"country": null}}), "country"),
        (json!({"external_user_details": {"onboarded_at": null}}), "onboarded_at"),
    ] {
        let refused = updated(profile.clone(), body).unwrap_err();
        assert_eq!(refused.status, 400);
        assert!(refused.message.contains(field), "{field}: {}", refused.message);
    }
    let nulls = json!({"name": null, "access_type": null, "metadata": null});
    assert_eq!(updated(profile.clone(), nulls).unwrap(), profile);
}

#[test]
fn an_update_replaces_what_it_sends_and_merges_metadata() {
    // UP-6.
    let profile = created(json!({
        "name": "Ada",
        "external_user_details": {"country": "US", "reference_id": "u1"},
        "metadata": {"a": "1", "b": "2"},
    }))
    .unwrap();
    let after = updated(
        profile,
        json!({"external_user_details": {"country": "CA"}, "metadata": {"a": "", "c": "3"}}),
    )
    .unwrap();
    assert_eq!(after.name.as_deref(), Some("Ada"));
    assert_eq!(after.external_user_details.country.as_deref(), Some("CA"));
    assert_eq!(after.external_user_details.reference_id.as_deref(), Some("u1"));
    assert_eq!(serde_json::to_value(&after.metadata).unwrap(), json!({"b": "2", "c": "3"}));
}

#[test]
fn a_key_an_update_removes_is_held_to_the_same_limits() {
    // UP-3.
    let profile = created(json!({"metadata": {"plan": "pro"}})).unwrap();
    for key in ["a\u{0}b".to_owned(), "k".repeat(65)] {
        let refused = updated(profile.clone(), json!({"metadata": {key: ""}})).unwrap_err();
        assert_eq!(refused.status, 400);
        assert!(refused.message.contains("metadata"), "{}", refused.message);
    }
    assert!(updated(profile, json!({"metadata": {"k".repeat(64): ""}})).is_ok());
}

#[test]
fn the_sixteen_metadata_keys_are_counted_as_sent_and_after_an_update_is_merged() {
    // UP-3.
    let sixteen: serde_json::Map<String, Value> = (0..16).map(|i| (format!("k{i}"), json!("v"))).collect();
    let profile = created(json!({"metadata": sixteen})).unwrap();
    assert_eq!(updated(profile.clone(), json!({"metadata": {"new": "v"}})).unwrap_err().status, 400);
    assert!(updated(profile.clone(), json!({"metadata": {"k0": "", "new": "v"}})).is_ok());
    let removed: serde_json::Map<String, Value> = (0..17).map(|i| (format!("k{i}"), json!(""))).collect();
    let refused = updated(profile, json!({ "metadata": removed })).unwrap_err();
    assert_eq!(refused.status, 400, "17 keys sent, all to remove");
    assert!(refused.message.contains("metadata"), "{}", refused.message);
}

#[test]
fn an_update_moves_the_update_time_and_never_back() {
    // UP-6.
    let profile = created(json!({})).unwrap();
    let at = |raw: &str| serde_json::from_value::<Timestamp>(json!(raw)).unwrap();
    let (earlier, later) = (at("2026-12-29T09:59:59Z"), at("2026-12-29T10:00:01Z"));
    let change = |at| UpdateUserProfileRequest::default().checked(at).unwrap();
    let after = profile.updated(change(later)).unwrap();
    assert_eq!((after.created_at, after.updated_at), (now(), later));
    assert_eq!(after.updated(change(earlier)).unwrap().updated_at, later, "one that waited for it");
}

#[test]
fn every_value_of_an_enum_is_accepted() {
    // UP-3.
    for (field, values) in [
        ("account_status", vec!["active", "suspended", "blocked"]),
        ("entity_type", vec!["individual", "business", "non_profit", "government"]),
    ] {
        for value in values {
            let profile = created(json!({"external_user_details": {field: value}})).unwrap();
            let wire = serde_json::to_value(UserProfileResponse::from(profile)).unwrap();
            assert_eq!(wire["external_user_details"][field], value);
        }
    }
    for value in ["application", "passthrough"] {
        let profile = created(json!({"access_type": value})).unwrap();
        assert_eq!(serde_json::to_value(profile.access_type).unwrap(), value);
    }
}

#[test]
fn a_time_sent_with_an_offset_is_returned_in_utc_with_six_fraction_digits() {
    // UP-2.
    let sent = json!({"external_user_details": {"onboarded_at": "2026-12-01T20:30:00-04:00"}});
    let wire = serde_json::to_value(UserProfileResponse::from(created(sent).unwrap())).unwrap();
    assert_eq!(wire["external_user_details"]["onboarded_at"], "2026-12-02T00:30:00.000000Z");
}
