use super::*;

#[test]
fn both_day_fields_restricted_is_a_union_and_one_alone_is_kept() {
    assert_eq!(crons("0 9 1 * MON"), ["0 9 1 * *", "0 9 * * MON"]);
    assert_eq!(crons("0 9 1,15 6 1-5"), ["0 9 1,15 6 *", "0 9 * 6 1-5"]);
    for one in ["0 9 1 * *", "0 9 * * MON", "* * * * *"] {
        assert_eq!(crons(one), [one]);
    }
}

#[test]
fn temporal_s_own_refusal_is_not_an_invalid_spec() {
    let target = FireTarget::new("deployment", "depl_1");
    let answer = temporalio_client::tonic::Status::invalid_argument("no");
    let error = refused(&target, ScheduleError::Rpc(answer));
    assert!(matches!(error, SchedulerError::Refused(_)), "{error:?}");
}

#[test]
fn only_a_detail_that_names_the_namespace_makes_a_not_found_unavailable() {
    use temporalio_common::protos::google::rpc;
    use temporalio_common::protos::temporal::api::errordetails::v1::{
        NamespaceNotFoundFailure, NotFoundFailure,
    };
    use temporalio_common::protos::utilities::{encode_status_details, pack_any};

    let target = FireTarget::new("deployment", "depl_1");
    let answer = |detail| {
        let details = encode_status_details(&rpc::Status { details: vec![detail], ..Default::default() });
        refused(&target, ScheduleError::Rpc(Status::with_details(Code::NotFound, "no", details.into())))
    };
    let url = |name: &str| format!("type.googleapis.com/temporal.api.errordetails.v1.{name}");
    let namespace = NamespaceNotFoundFailure { namespace: "gone".into() };
    let error = answer(pack_any(url("NamespaceNotFoundFailure"), &namespace).unwrap());
    assert!(matches!(error, SchedulerError::Unavailable(_)), "{error:?}");
    let schedule = NotFoundFailure { current_cluster: "east".into(), active_cluster: "west".into() };
    let error = answer(pack_any(url("NotFoundFailure"), &schedule).unwrap());
    assert!(matches!(error, SchedulerError::Unknown(_)), "{error:?}");
}
