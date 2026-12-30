use super::ApiError;

// The message and extra fields can quote what a caller sent, and an operation's span logs its error's
// `Debug` text.
impl std::fmt::Debug for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { status, error_type, .. } = self;
        f.debug_struct("ApiError")
            .field("status", status)
            .field("error_type", error_type)
            .finish_non_exhaustive()
    }
}
