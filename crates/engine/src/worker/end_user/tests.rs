use sessions::types::{Session, SessionId};
use shared::WorkspaceId;

use super::{USER_ID, end_user};

const SESSION: &str = include_str!("../../../../../conformance/fixtures/session.create.json");

fn session(person: Option<&str>) -> Session {
    let mut session: Session = serde_json::from_str(SESSION).unwrap();
    session.id = SessionId::generate();
    session.metadata.0.clear();
    if let Some(id) = person {
        session.metadata.0.insert(USER_ID.into(), id.into());
    }
    session
}

fn named(ws: &str, session: &Session) -> String {
    end_user(&WorkspaceId::new(ws), session)
}

#[test]
fn one_person_has_one_name_in_all_their_sessions() {
    assert_eq!(named("w", &session(Some("ada"))), named("w", &session(Some("ada"))));
}

#[test]
fn people_and_workspaces_do_not_share_a_name() {
    let ada = named("w", &session(Some("ada")));
    assert_ne!(ada, named("w", &session(Some("bob"))));
    assert_ne!(ada, named("other", &session(Some("ada"))));
}

#[test]
fn a_session_that_names_nobody_goes_by_itself() {
    let alone = session(None);
    assert_eq!(named("w", &alone), named("w", &alone));
    assert_ne!(named("w", &alone), named("w", &session(None)));
    assert_ne!(named("w", &session(Some(" "))), named("w", &session(Some(" "))));
}

#[test]
fn a_person_named_as_a_session_is_not_that_session() {
    let alone = session(None);
    let id = alone.id.to_string();
    assert_ne!(named("w", &alone), named("w", &session(Some(&id))));
}

#[test]
fn the_name_does_not_show_the_id() {
    let name = named("w", &session(Some("ada@example.com")));
    assert_eq!(name.len(), 64);
    assert!(name.chars().all(|c| c.is_ascii_hexdigit()));
}
