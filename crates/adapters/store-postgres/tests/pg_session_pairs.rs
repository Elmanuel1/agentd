//! The egress proxy controller's session pair read over live Postgres: the `controller_session_pairs`
//! view (V36) and the index on `sessions (session_id)` behind it (V35). Gated by `AGENTD_PG_TESTS=1`
//! + `DATABASE_URL`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use diesel::sql_types::{Bool, Text};
use diesel_async::RunQueryDsl;
use sessions::store::SessionsStore;
use sessions::types::{Session, SessionId};
use shared::{Timestamp, WorkspaceId};
use store_postgres::{PgBackend, PgSessionsStore};

fn enabled() -> bool {
    std::env::var("AGENTD_PG_TESTS").as_deref() == Ok("1")
}

async fn backend() -> PgBackend {
    let url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://agentd:agentd@localhost:5432/agentd".into());
    PgBackend::connect(&url).await.unwrap()
}

#[derive(diesel::QueryableByName)]
struct Pair {
    #[diesel(sql_type = Text)]
    workspace_id: String,
    #[diesel(sql_type = Text)]
    environment_id: String,
}

#[derive(diesel::QueryableByName)]
struct Line {
    #[diesel(sql_type = Text)]
    line: String,
}

#[derive(diesel::QueryableByName)]
struct Valid {
    #[diesel(sql_type = Bool)]
    valid: bool,
}

async fn line(pg: &PgBackend, sql: &str) -> String {
    let mut conn = pg.diesel.get().await.unwrap();
    let row: Line = diesel::sql_query(sql).get_result(&mut *conn).await.unwrap();
    row.line
}

#[tokio::test]
async fn a_session_id_reads_its_workspace_and_environment() {
    if !enabled() {
        return;
    }
    let pg = backend().await;
    let micros = Timestamp::now().as_datetime().timestamp_micros();
    let ws = WorkspaceId::new(format!("wrkspc_pairs{micros}"));
    let mut s: Session =
        serde_json::from_str(include_str!("../../../../conformance/fixtures/session.create.json")).unwrap();
    s.id = SessionId::generate();
    s.environment_id = format!("env_pairs{micros}");
    PgSessionsStore::new(pg.clone()).insert(&ws, s.clone()).await.unwrap();

    let mut conn = pg.diesel.get().await.unwrap();
    let pair: Pair = diesel::sql_query(
        "SELECT workspace_id, environment_id FROM controller_session_pairs WHERE session_id = $1",
    )
    .bind::<Text, _>(s.id.as_str())
    .get_result(&mut *conn)
    .await
    .unwrap();
    assert_eq!((pair.workspace_id, pair.environment_id), (ws.as_str().to_owned(), s.environment_id));
}

#[tokio::test]
async fn the_view_has_only_the_three_pair_columns() {
    if !enabled() {
        return;
    }
    let pg = backend().await;
    let columns = line(
        &pg,
        "SELECT string_agg(column_name::text, ',' ORDER BY ordinal_position) AS line
           FROM information_schema.columns WHERE table_name = 'controller_session_pairs'",
    )
    .await;
    assert_eq!(columns, "session_id,workspace_id,environment_id");
}

#[tokio::test]
async fn sessions_are_indexed_by_session_id_alone() {
    if !enabled() {
        return;
    }
    let pg = backend().await;
    let def =
        line(&pg, "SELECT indexdef AS line FROM pg_indexes WHERE indexname = 'sessions_session_id_idx'")
            .await;
    assert!(def.ends_with("ON public.sessions USING btree (session_id)"), "{def}");
    let mut conn = pg.diesel.get().await.unwrap();
    let index: Valid = diesel::sql_query(
        "SELECT indisvalid AS valid FROM pg_index WHERE indexrelid = 'sessions_session_id_idx'::regclass",
    )
    .get_result(&mut *conn)
    .await
    .unwrap();
    assert!(index.valid);
}
