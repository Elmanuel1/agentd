use aws_sdk_bedrockruntime::operation::converse::ConverseError;
use aws_smithy_runtime_api::client::result::ConnectorError;
use test_support::LogLines;

use super::*;

type Failure = SdkError<ConverseError, HttpResponse>;

#[test]
fn d79_to_d86_a_failure_with_no_response_is_named_by_the_sdk() {
    let failures: [(&str, fn() -> ConnectorError); 3] = [
        ("connection reset", || ConnectorError::io("connection reset".into())),
        ("connect timed out", || ConnectorError::timeout("connect timed out".into())),
        ("no credentials", || ConnectorError::user("no credentials".into())),
    ];
    let retried =
        failures.map(|(said, error)| (said, SdkError::dispatch_failure(error()), "DispatchFailure", "WARN"));
    let refused: Failure = SdkError::construction_failure("no model id");
    let refused = ("no model id", refused, "ConstructionFailure", "INFO");
    for (said, failure, kind, level) in retried.into_iter().chain([refused]) {
        let class = if level == "WARN" { ErrorClass::Retryable } else { ErrorClass::Fatal };
        for api in ["invoke", "converse"] {
            let (lines, _guard) = LogLines::capture();
            let error = Attempt::new("m", api).failed(&failure);
            assert_eq!((error.class, error.kind.as_str()), (class, kind), "{said}");
            assert!(error.message.contains(said), "{error}");
            let logged = lines.holding("bedrock: a model call failed");
            assert_eq!(logged.len(), 1, "{said}");
            let fields = ["level", "model", "api", "code", "class"].map(|f| logged[0][f].as_str().unwrap());
            assert_eq!(fields, [level, "m", api, kind, class.as_str()]);
            assert!(logged[0]["status"].is_null() && logged[0]["request_id"].is_null(), "{said}");
        }
    }
}
