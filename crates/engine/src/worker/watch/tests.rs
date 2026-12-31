use sessions::events::UserEvent;
use sessions::store::{
    AnswerCheck, EventFilter, NativeEngineReads, NativeSessionEventLog, NativeSessionEventReads, Wake,
};
use shared::{ApiError, Pagination, Timestamp};

use super::*;

/// A log whose every read gives the same answer.
struct Reads(Result<Vec<Event>, StoreError>);

impl NativeEngineReads for Reads {}

impl NativeSessionEventReads for Reads {
    async fn events(&self, _: &WorkspaceId, _: &SessionId) -> Result<Vec<Event>, StoreError> {
        self.0.clone()
    }
    async fn unprocessed_events(&self, _: &WorkspaceId, _: &SessionId) -> Result<Vec<Event>, StoreError> {
        self.0.clone()
    }
    async fn events_page(
        &self,
        _: &WorkspaceId,
        _: &SessionId,
        _: &EventFilter,
        _: &Pagination,
    ) -> Result<Vec<Event>, StoreError> {
        self.0.clone()
    }
    async fn processed_since(
        &self,
        _: &WorkspaceId,
        _: &SessionId,
        _: Timestamp,
        _: usize,
        _: usize,
    ) -> Result<Vec<Event>, StoreError> {
        self.0.clone()
    }
}

impl NativeSessionEventLog for Reads {
    async fn append_events(
        &self,
        _: &WorkspaceId,
        _: &SessionId,
        _: &[Event],
        _: Wake,
    ) -> Result<(), StoreError> {
        Ok(())
    }
    async fn update_processed_at(
        &self,
        _: &WorkspaceId,
        _: &SessionId,
        _: &[EventId],
        _: Timestamp,
    ) -> Result<Vec<Event>, StoreError> {
        Ok(Vec::new())
    }
    async fn append_answers(
        &self,
        _: &WorkspaceId,
        _: &SessionId,
        _: &[EventId],
        _: &[Event],
        _: &AnswerCheck<'_>,
        _: Wake,
    ) -> Result<Result<(), ApiError>, StoreError> {
        Ok(Ok(()))
    }
    async fn delete_events_of(&self, _: &[(WorkspaceId, SessionId)]) -> Result<(), StoreError> {
        Ok(())
    }
}

fn watch(read: Result<Vec<Event>, StoreError>) -> Watch {
    Watch {
        rx: broadcast::channel(1).1,
        log: Arc::new(Reads(read)),
        ws: WorkspaceId::new("w"),
        id: SessionId::generate(),
        known: HashSet::new(),
    }
}

#[tokio::test]
async fn a_failed_read_does_not_say_the_client_stopped() {
    let unread = watch(Err(StoreError::Conflict));
    assert_eq!(unread.stopped().await, Err(StoreError::Conflict), "before a call, the step fails");
    assert!(!unread.stopped_since().await, "after one, its result is kept");
    let interrupt = Event::new(UserEvent::Interrupt {}.into());
    assert!(watch(Ok(vec![interrupt])).stopped_since().await);
    assert!(!watch(Ok(Vec::new())).stopped_since().await);
}
