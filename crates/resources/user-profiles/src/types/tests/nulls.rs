//! What `null` means in a create and in an update.

use super::*;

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
