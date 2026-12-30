//! Debezium's include list names every tracked table (each table with a `_history_stamp` trigger) and
//! the session events the live streams carry, keyed by session.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

/// The tables the migrations give a `_history_stamp` trigger.
fn tracked_tables() -> Vec<String> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/migrations");
    let mut tables = vec![];
    for entry in std::fs::read_dir(dir).unwrap() {
        let sql = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        for line in sql.lines() {
            let Some(rest) = line
                .strip_prefix("create trigger ")
                .or_else(|| line.strip_prefix("create or replace trigger "))
            else {
                continue;
            };
            if let Some((_, table)) = rest.split_once("_history_stamp before insert or update on ") {
                tables.push(table.trim().to_owned());
            }
        }
    }
    tables.sort();
    tables
}

#[test]
fn debezium_reads_every_tracked_table() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../docker/debezium/application.properties");
    let properties = std::fs::read_to_string(path).unwrap();
    let list =
        properties.lines().find_map(|l| l.strip_prefix("debezium.source.table.include.list=")).unwrap();
    let included: Vec<&str> = list.split(',').filter_map(|t| t.strip_prefix("public.")).collect();
    let tables = tracked_tables();
    assert_eq!(tables.len(), 22);
    let missing: Vec<&String> = tables.iter().filter(|t| !included.contains(&t.as_str())).collect();
    assert_eq!(missing, Vec::<&String>::new());
}

#[test]
fn debezium_keys_session_events_by_session_with_records_up_to_72_mib() {
    // LS-12
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../docker/debezium/application.properties");
    let properties = std::fs::read_to_string(path).unwrap();
    let value = |key: &str| properties.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('='));
    let list = value("debezium.source.table.include.list").unwrap();
    assert!(list.split(',').any(|t| t == "public.session_events"), "{list}");
    assert_eq!(
        value("debezium.source.message.key.columns"),
        Some("public.session_events:workspace_id,session_id")
    );
    assert_eq!(value("debezium.sink.kafka.producer.max.request.size"), Some("75497472"));
    assert_eq!(value("debezium.sink.kafka.producer.buffer.memory"), Some("75497472"));
}

#[test]
fn the_change_feed_and_the_history_leave_user_profiles_out() {
    // UP-22.
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../docker/debezium/application.properties");
    let properties = std::fs::read_to_string(path).unwrap();
    assert!(!properties.contains("user_profiles"));
    assert!(!tracked_tables().contains(&"user_profiles".to_owned()));
}
