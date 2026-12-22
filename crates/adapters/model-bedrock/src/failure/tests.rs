use aws_sdk_bedrockruntime::operation::converse::ConverseError;
use aws_smithy_runtime_api::client::result::ConnectorError;

use super::*;

fn mapped(error: SdkError<ConverseError, HttpResponse>) -> ModelError {
    Attempt::new("m", "converse").failed(&error)
}

#[test]
fn d79_to_d86_a_failure_with_no_response_is_named_by_the_sdk() {
    let refused = SdkError::dispatch_failure(ConnectorError::timeout("connect timed out".into()));
    let error = mapped(refused);
    assert_eq!((error.class, error.kind.as_str()), (ErrorClass::Retryable, "DispatchFailure"), "D81");
    assert!(error.message.contains("connect timed out"), "{}", error.message);
    let error = mapped(SdkError::construction_failure("no model id"));
    assert_eq!((error.class, error.kind.as_str()), (ErrorClass::Fatal, "ConstructionFailure"), "D85");
}
