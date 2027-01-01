//! Which outcome an operation's error is: a refusal the caller can fix, or a failure.

/// The kinds of the errors that refuse the caller: a blocked MCP host (`FireRefusal`), what an endpoint
/// operation refuses (`EndpointError`), and a schedule that does not parse or is not there (`SchedulerError`).
const REFUSALS: [&str; 9] = [
    "EgressBlocked",
    "InvalidUrl",
    "InvalidId",
    "TooManySecrets",
    "LastSecret",
    "Store(Exists)",
    "Store(NotFound)",
    "InvalidSpec",
    "UnknownSchedule",
];

/// The outcome an `#[instrument(err)]` error records: `rejected` for a refusal
/// the caller can fix, `error` for anything else. An `ApiError` says which by
/// its status; any other error by its kind, matched whole.
pub(super) fn classify(error: &str) -> &'static str {
    let api = error.strip_prefix("Api(").unwrap_or(error).strip_prefix("ApiError { status: ");
    let status = api.and_then(|rest| rest.split(',').next()?.parse::<u16>().ok());
    let rejected = status.map_or_else(|| REFUSALS.contains(&error), |s| (400..500).contains(&s));
    if rejected { "rejected" } else { "error" }
}

#[cfg(test)]
mod tests {
    use sessions::service::FireRefusal;
    use shared::ApiError;
    use shared::ports::SchedulerError;
    use webhooks::{EndpointError, StoreError};

    use super::*;

    #[test]
    fn caller_refusals_are_rejected_not_errors() {
        assert_eq!(classify("ApiError { status: 404, error_type: NotFound, .. }"), "rejected");
        assert_eq!(classify("ApiError { status: 409, error_type: InvalidRequest, .. }"), "rejected");
        let egress = FireRefusal::Api(ApiError::not_found("gone"));
        assert_eq!(classify(&format!("{egress:?}")), "rejected");
        assert_eq!(classify(&format!("{:?}", FireRefusal::EgressBlocked)), "rejected");
        let text = || "caller's text".to_owned();
        for refused in [
            EndpointError::InvalidUrl(text()),
            EndpointError::InvalidId(text()),
            EndpointError::TooManySecrets,
            EndpointError::LastSecret,
            EndpointError::Store(StoreError::Exists(text())),
            EndpointError::Store(StoreError::NotFound(text())),
        ] {
            let kind = format!("{refused:?}");
            assert_eq!(classify(&kind), "rejected", "{kind}");
            assert!(!kind.contains("caller's text"), "{kind}");
        }
        let schedule = format!("{:?}", SchedulerError::InvalidSpec(text()));
        assert_eq!((classify(&schedule), schedule.as_str()), ("rejected", "InvalidSpec"));
        let gone = format!("{:?}", SchedulerError::Unknown(text()));
        assert_eq!(classify(&gone), "rejected", "a schedule that is not there");
        let outside = format!("{:?}", SchedulerError::Refused(text()));
        assert_eq!(
            (classify(&outside), outside.as_str()),
            ("error", "Refused"),
            "the scheduler's own refusal"
        );
    }

    #[test]
    fn a_failure_whose_text_looks_like_a_refusal_is_an_error() {
        assert_eq!(classify("Status(404)"), "error", "an outside service's status");
        assert_eq!(classify("ModelError { kind: \"404\", message: \"status: 404\" }"), "error");
        assert_eq!(classify("NotFoundElsewhere"), "error");
        assert_eq!(classify("ApiError { status: 500, error_type: ApiError }"), "error");
        assert_eq!(classify("ApiError { status: 529, error_type: OverloadedError }"), "error");
        assert_eq!(classify("Backend(BackendError(\"connection reset\"))"), "error");
    }
}
