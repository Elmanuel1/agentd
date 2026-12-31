//! User profiles over Postgres, through their service. Gated by `AGENTD_PG_TESTS`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod locks;
mod org;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ::organizations::registry::{OrganizationsStore, StoreError};
use diesel::sql_types::{BigInt, Text};
use diesel_async::RunQueryDsl;
use serde_json::{Value, json};
use shared::{AuthContext, ListQuery, OrgId, Page, Timestamp, WorkspaceId};
use store_postgres::{PgBackend, PgOrganizationsStore, PgUserProfilesStore};
use test_support::user_profile_scenarios;
use user_profiles::UserProfilesService;
use user_profiles::types::{UserProfile, UserProfileList};

struct Rig {
    pg: PgBackend,
    service: UserProfilesService,
    ctx: AuthContext,
}

impl Rig {
    async fn new() -> Option<Self> {
        if std::env::var("AGENTD_PG_TESTS").as_deref() != Ok("1") {
            return None;
        }
        let url = std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://agentd:agentd@localhost:5432/agentd".into());
        let pg = PgBackend::connect(&url).await.unwrap();
        let service = UserProfilesService::new(Arc::new(PgUserProfilesStore::new(pg.clone())));
        let ctx = context(&pg).await;
        Some(Self { pg, service, ctx })
    }

    async fn create(&self, body: Value) -> UserProfile {
        self.service.create(&self.ctx, serde_json::from_value(body).unwrap()).await.unwrap()
    }

    /// The cursor after the first page of `limit`.
    async fn page_after(&self, limit: usize) -> String {
        self.page(&format!("limit={limit}")).await.1.unwrap()
    }

    /// The names of the page `query` asks for, and the cursor after it.
    async fn page(&self, query: &str) -> (Vec<Option<String>>, Option<String>) {
        let list = UserProfileList::parse(&ListQuery::parse(query).unwrap()).unwrap();
        let page = Page::from_fetched(self.service.list(&self.ctx, &list).await.unwrap(), &list.page);
        (page.data.into_iter().map(|p| p.name).collect(), page.next_page)
    }
}

/// A caller of an organization of its own.
async fn context(pg: &PgBackend) -> AuthContext {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let at = Timestamp::now().as_datetime().timestamp_micros();
    let id = format!("org_up{at}_{}", SEQ.fetch_add(1, Ordering::Relaxed));
    org::ensure(pg, &id).await;
    AuthContext {
        org: OrgId::new(id),
        workspace: WorkspaceId::new("wrkspc_a"),
        api_key_id: "apikey_a".into(),
    }
}

fn names(names: &[&str]) -> Vec<Option<String>> {
    names.iter().map(|n| Some((*n).to_owned())).collect()
}

#[tokio::test]
async fn a_profile_is_read_from_any_workspace_of_its_organization_and_from_no_other() {
    // UP-5, UP-9.
    let Some(rig) = Rig::new().await else { return };
    let made = rig.create(json!({"name": "Ada", "metadata": {"plan": "pro"}})).await;
    let id = made.id.as_str();
    let elsewhere = AuthContext { workspace: WorkspaceId::new("wrkspc_b"), ..rig.ctx.clone() };
    assert_eq!(rig.service.get(&elsewhere, id).await.unwrap(), made);

    let stranger = context(&rig.pg).await;
    let update = || serde_json::from_value(json!({"name": "x"})).unwrap();
    assert_eq!(rig.service.get(&stranger, id).await.unwrap_err().status, 404);
    assert_eq!(rig.service.update(&stranger, id, update()).await.unwrap_err().status, 404);
    assert_eq!(rig.service.delete(&stranger, id).await.unwrap_err().status, 404);
    assert_eq!(rig.service.check_named(&stranger, id).await.unwrap_err().status, 400);
    assert_eq!(rig.service.get(&rig.ctx, id).await.unwrap(), made, "the stranger changed nothing");
}

#[tokio::test]
async fn a_delete_leaves_no_copy_of_the_profile() {
    // UP-8, UP-9, UP-22.
    let Some(rig) = Rig::new().await else { return };
    let id = rig.create(json!({"name": "Ada"})).await.id;
    rig.service.delete(&rig.ctx, id.as_str()).await.unwrap();
    assert_eq!(rig.service.get(&rig.ctx, id.as_str()).await.unwrap_err().status, 404);
    assert_eq!(rig.service.delete(&rig.ctx, id.as_str()).await.unwrap_err().status, 404);

    #[derive(diesel::QueryableByName)]
    struct Count {
        #[diesel(sql_type = BigInt)]
        n: i64,
    }
    let mut conn = rig.pg.diesel.get().await.unwrap();
    let triggers: Count = diesel::sql_query(
        "SELECT count(*) AS n FROM pg_trigger WHERE tgrelid = 'user_profiles'::regclass AND NOT tgisinternal",
    )
    .get_result(&mut *conn)
    .await
    .unwrap();
    assert_eq!(triggers.n, 0, "nothing records the table's changes");
}

#[tokio::test]
async fn overlapping_updates_keep_what_each_changed() {
    // UP-7.
    let Some(rig) = Rig::new().await else { return };
    let id = rig.create(json!({})).await.id;
    let update = |i: usize| {
        let (service, ctx, id) = (&rig.service, &rig.ctx, &id);
        async move {
            let key = format!("k{i}");
            let body = serde_json::from_value(json!({"metadata": {key: "v"}})).unwrap();
            service.update(ctx, id.as_str(), body).await.unwrap();
        }
    };
    tokio::join!(update(0), update(1), update(2), update(3), update(4), update(5));
    assert_eq!(rig.service.get(&rig.ctx, id.as_str()).await.unwrap().metadata.0.len(), 6);
}

#[tokio::test]
async fn a_refused_update_stores_nothing() {
    // UP-3.
    let Some(rig) = Rig::new().await else { return };
    let made = rig.create(json!({"name": "Ada"})).await;
    let body = serde_json::from_value(json!({"name": "", "metadata": {"a": "1"}})).unwrap();
    assert_eq!(rig.service.update(&rig.ctx, made.id.as_str(), body).await.unwrap_err().status, 400);
    assert_eq!(rig.service.get(&rig.ctx, made.id.as_str()).await.unwrap(), made);
}

#[tokio::test]
async fn a_list_pages_in_the_order_asked_for() {
    // UP-10, UP-11, UP-12.
    let Some(rig) = Rig::new().await else { return };
    for name in ["bob", "Ada", "cleo"] {
        rig.create(json!({"name": name})).await;
    }
    assert_eq!(rig.page("").await, (names(&["cleo", "Ada", "bob"]), None), "newest first");
    assert_eq!(rig.page("order=asc").await.0, names(&["bob", "Ada", "cleo"]));

    rig.create(json!({})).await;
    let unnamed_last = |sorted: &[&str]| [names(sorted), vec![None]].concat();
    assert_eq!(rig.page("order_by=name&order=asc").await.0, unnamed_last(&["Ada", "bob", "cleo"]));
    assert_eq!(rig.page("order_by=name").await.0, unnamed_last(&["cleo", "bob", "Ada"]));

    let (first, next) = rig.page("order_by=name&order=asc&limit=3").await;
    assert_eq!(first, names(&["Ada", "bob", "cleo"]));
    let rest = rig.page(&format!("order_by=name&order=asc&limit=3&page={}", next.unwrap())).await;
    assert_eq!(rest, (vec![None], None));

    assert_eq!(rig.page("enforcement_status[]=banned&enforcement_status[]=pending").await.0, vec![]);
    assert_eq!(rig.page("enforcement_status[]=banned&enforcement_status[]=unrestricted").await.0.len(), 4);
}

#[test]
fn a_list_refuses_a_value_or_a_parameter_it_does_not_know() {
    // UP-23.
    for query in
        ["limit=0", "limit=101", "order=up", "order_by=id", "enforcement_status[]=ok", "page=nope", "name=x"]
    {
        let refused = ListQuery::parse(query).and_then(|q| UserProfileList::parse(&q)).unwrap_err();
        assert_eq!(refused.status, 400, "{query}");
    }
}

#[tokio::test]
async fn an_organization_with_a_profile_is_not_deleted() {
    // UP-25.
    let Some(rig) = Rig::new().await else { return };
    let id = rig.create(json!({"name": "Ada"})).await.id;
    let organizations = PgOrganizationsStore::new(rig.pg.clone());
    let refused = organizations.delete(&rig.ctx.org).await.unwrap_err();
    assert!(matches!(&refused, StoreError::NotEmpty(_, table) if table == "user_profiles"), "{refused:?}");
    rig.service.get(&rig.ctx, id.as_str()).await.unwrap();

    rig.service.delete(&rig.ctx, id.as_str()).await.unwrap();
    organizations.delete(&rig.ctx.org).await.unwrap();
}

/// `n` profiles named in turn from `names`, in an organization of their own.
async fn filled(pg: &PgBackend, names: &[Option<&str>], n: usize) -> Rig {
    let service = UserProfilesService::new(Arc::new(PgUserProfilesStore::new(pg.clone())));
    let rig = Rig { pg: pg.clone(), service, ctx: context(pg).await };
    for name in names.iter().cycle().take(n) {
        rig.create(json!({"name": name})).await;
    }
    rig
}

/// Where each profile of the organization stands when the database sorts them by ID, which breaks ties.
async fn ranks(rig: &Rig) -> HashMap<String, usize> {
    #[derive(diesel::QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        id: String,
    }
    let mut conn = rig.pg.diesel.get().await.unwrap();
    let rows: Vec<Row> = diesel::sql_query(
        "SELECT user_profile_id AS id FROM user_profiles WHERE org_id = $1 ORDER BY user_profile_id",
    )
    .bind::<Text, _>(rig.ctx.org.as_str())
    .get_results(&mut *conn)
    .await
    .unwrap();
    rows.into_iter().enumerate().map(|(rank, row)| (row.id, rank)).collect()
}

/// `all` in the order a list gives them: a profile with no name comes last in either direction.
fn sorted<'a>(
    all: &'a [UserProfile],
    ranks: &HashMap<String, usize>,
    by_name: bool,
    descending: bool,
) -> Vec<&'a UserProfile> {
    let name = |p: &UserProfile| p.name.as_ref().map(|n| n.to_ascii_lowercase());
    let mut sorted: Vec<&UserProfile> = all.iter().collect();
    sorted.sort_by(|a, b| {
        let value = if by_name { name(a).cmp(&name(b)) } else { a.created_at.cmp(&b.created_at) };
        let order = value.then(ranks[a.id.as_str()].cmp(&ranks[b.id.as_str()]));
        let unnamed = (by_name && a.name.is_none()).cmp(&(by_name && b.name.is_none()));
        unnamed.then(if descending { order.reverse() } else { order })
    });
    sorted
}

#[tokio::test]
async fn list_scenarios() {
    let Some(rig) = Rig::new().await else { return };
    let rows = user_profile_scenarios("list");
    assert_eq!(rows.len(), 616);
    for (kind, names) in [
        ("mixed-case", [Some("bob"), Some("Ada"), Some("cleo"), Some("Bea")]),
        ("same-name", [Some("Ada"); 4]),
        ("some-missing", [None, Some("bob"), None, Some("Ada")]),
        ("non-ascii", [Some("É"), Some("é"), Some("zoe"), Some("Eve")]),
    ] {
        // One more than the largest page, so every page size has a next page.
        let rig = filled(&rig.pg, &names, 101).await;
        let everyone = UserProfileList::parse(&ListQuery::parse("limit=100&order=asc").unwrap()).unwrap();
        let all = rig.service.list(&rig.ctx, &everyone).await.unwrap();
        assert_eq!(all.len(), 101);
        let ranks = ranks(&rig).await;
        for row in rows.iter().filter(|r| r["names"] == kind) {
            let id = row["ID"];
            let limit = match row["limit"] {
                "absent" => 20,
                n => n.parse().unwrap(),
            };
            let status =
                if row["status-spelling"] == "plain" { "enforcement_status" } else { "enforcement_status[]" };
            let mut query: Vec<String> = Vec::new();
            for (column, field) in [("order-by", "order_by"), ("order", "order"), ("limit", "limit")] {
                if row[column] != "absent" {
                    query.push(format!("{field}={}", row[column]));
                }
            }
            match row["page"] {
                "first" => {}
                // A limit that is refused has no page of its own to follow.
                "next" => query.push(format!("page={}", rig.page_after(limit.clamp(1, 100)).await)),
                "invalid" => query.push("page=nope".into()),
                other => panic!("{other}"),
            }
            query.extend(match row["status"] {
                "absent" => vec![],
                "unrestricted" => vec![format!("{status}=unrestricted")],
                "others-only" => vec![format!("{status}=banned"), format!("{status}=pending")],
                "both" => vec![format!("{status}=banned"), format!("{status}=unrestricted")],
                "unknown" => vec![format!("{status}=ok")],
                other => panic!("{other}"),
            });
            if row["query"] == "unknown-parameter" {
                query.push("name=x".into());
            }
            if row["beta-parameter"] == "sent" {
                query.push("beta=true".into());
            }
            let list = ListQuery::parse(&query.join("&")).and_then(|q| UserProfileList::parse(&q));
            if row["Expect"].starts_with("`400`") {
                assert_eq!(list.expect_err(id).status, 400, "{id}");
                continue;
            }
            let list = list.unwrap();
            let page = Page::from_fetched(rig.service.list(&rig.ctx, &list).await.unwrap(), &list.page);
            if row["status"] == "others-only" {
                assert!(page.data.is_empty() && page.next_page.is_none(), "{id}");
                continue;
            }
            let start = if row["page"] == "next" { limit } else { 0 };
            assert_eq!(page.data.len(), limit.min(101 - start), "{id}");
            assert_eq!(page.next_page.is_some(), start + limit < 101, "{id}");
            let expected = sorted(&all, &ranks, row["order-by"] == "name", row["order"] != "asc");
            let got: Vec<&UserProfile> = page.data.iter().collect();
            assert_eq!(got, expected[start..start + got.len()], "{id}");
        }
    }
}

#[tokio::test]
async fn a_name_sorts_by_the_case_of_ascii_letters_only() {
    // UP-11.
    let Some(rig) = Rig::new().await else { return };
    for name in ["é", "É", "b", "A"] {
        rig.create(json!({"name": name})).await;
    }
    assert_eq!(rig.page("order_by=name&order=asc").await.0, names(&["A", "b", "É", "é"]));
}

#[tokio::test]
async fn a_list_gives_twenty_by_default_and_a_cursor_only_when_more_remain() {
    // UP-10.
    let Some(rig) = Rig::new().await else { return };
    assert_eq!(rig.page("").await, (vec![], None), "an organization with none");
    let named: Vec<String> = (0..21).map(|i| format!("n{i}")).collect();
    let named: Vec<Option<&str>> = named.iter().map(|n| Some(n.as_str())).collect();
    let rig = filled(&rig.pg, &named, 21).await;
    let (first, next) = rig.page("").await;
    assert_eq!(first.len(), 20);
    let (rest, end) = rig.page(&format!("page={}", next.unwrap())).await;
    assert_eq!((rest.len(), end), (1, None));
    let (all, end) = rig.page("limit=21").await;
    assert_eq!((all.len(), end), (21, None), "exactly the limit");
    assert_eq!([first, rest].concat(), all, "the two pages hold each profile once");
}

#[tokio::test]
async fn a_delete_between_two_pages_skips_one_profile() {
    // UP-10.
    let Some(rig) = Rig::new().await else { return };
    let first = rig.create(json!({"name": "a"})).await;
    for name in ["b", "c", "d"] {
        rig.create(json!({"name": name})).await;
    }
    let (read, next) = rig.page("order=asc&limit=2").await;
    assert_eq!(read, names(&["a", "b"]));
    rig.service.delete(&rig.ctx, first.id.as_str()).await.unwrap();
    let rest = rig.page(&format!("order=asc&limit=2&page={}", next.unwrap())).await;
    assert_eq!(rest, (names(&["d"]), None), "c moved to the page already read");
}

#[tokio::test]
async fn a_cursor_sent_with_another_order_is_a_position_in_that_order() {
    // UP-10.
    let Some(rig) = Rig::new().await else { return };
    for name in ["bob", "Ada", "cleo"] {
        rig.create(json!({"name": name})).await;
    }
    let (first, next) = rig.page("order=asc&limit=1").await;
    assert_eq!(first, names(&["bob"]));
    let next = next.unwrap();
    assert_eq!(rig.page(&format!("order=desc&page={next}")).await, (names(&["Ada", "bob"]), None));
    assert_eq!(
        rig.page(&format!("order_by=name&order=asc&page={next}")).await,
        (names(&["bob", "cleo"]), None)
    );
}

#[tokio::test]
async fn a_list_holds_its_organization_s_profiles_only() {
    // UP-10.
    let Some(mut rig) = Rig::new().await else { return };
    rig.create(json!({"name": "Ada"})).await;
    let home = rig.ctx.clone();
    rig.ctx = context(&rig.pg).await;
    rig.create(json!({"name": "Mallory"})).await;
    assert_eq!(rig.page("").await.0, names(&["Mallory"]));
    rig.ctx = AuthContext { workspace: WorkspaceId::new("wrkspc_b"), ..home };
    assert_eq!(rig.page("").await.0, names(&["Ada"]), "from another workspace");
}

#[tokio::test]
async fn two_creates_with_one_reference_make_two_profiles() {
    // UP-1.
    let Some(rig) = Rig::new().await else { return };
    let body = json!({"external_user_details": {"reference_id": "u1"}});
    let (one, two) = (rig.create(body.clone()).await, rig.create(body).await);
    assert_ne!(one.id, two.id);
    assert_eq!(rig.page("").await.0.len(), 2);
}

#[tokio::test]
async fn of_two_overlapping_updates_of_one_field_the_last_applied_wins() {
    // UP-7.
    let Some(rig) = Rig::new().await else { return };
    let id = rig.create(json!({"name": "Ada"})).await.id;
    let rename = |name: &str| {
        let body = serde_json::from_value(json!({"name": name, "metadata": {name: "v"}})).unwrap();
        rig.service.update(&rig.ctx, id.as_str(), body)
    };
    let (one, two) = tokio::join!(rename("Bea"), rename("Cleo"));
    let (one, two) = (one.unwrap(), two.unwrap());
    // The one applied last saw the other's change too.
    let last = if one.metadata.len() == 2 { one } else { two };
    assert_eq!(last.metadata.len(), 2);
    assert_eq!(rig.service.get(&rig.ctx, id.as_str()).await.unwrap(), last);
}

#[tokio::test]
async fn overlapping_updates_cannot_pass_the_sixteen_metadata_keys() {
    // UP-3, UP-7.
    let Some(rig) = Rig::new().await else { return };
    let fifteen: serde_json::Map<String, Value> = (0..15).map(|i| (format!("k{i}"), json!("v"))).collect();
    let id = rig.create(json!({"metadata": fifteen})).await.id;
    let add = |key: &str| {
        let body = serde_json::from_value(json!({"metadata": {key: "v"}})).unwrap();
        rig.service.update(&rig.ctx, id.as_str(), body)
    };
    let (one, two) = tokio::join!(add("a"), add("b"));
    let refused: Vec<u16> = [one, two].into_iter().filter_map(|r| r.err().map(|e| e.status)).collect();
    assert_eq!(refused, [400]);
    assert_eq!(rig.service.get(&rig.ctx, id.as_str()).await.unwrap().metadata.len(), 16);
}

#[tokio::test]
async fn an_update_that_waits_on_a_delete_finds_no_profile() {
    // UP-7, UP-9.
    let Some(rig) = Rig::new().await else { return };
    let id = rig.create(json!({"name": "Ada"})).await.id;
    let mut deleting = rig.pg.diesel.get().await.unwrap();
    let deleter: locks::Pid =
        diesel::sql_query("SELECT pg_backend_pid() AS pid").get_result(&mut *deleting).await.unwrap();
    diesel::sql_query("BEGIN").execute(&mut *deleting).await.unwrap();
    diesel::sql_query("DELETE FROM user_profiles WHERE user_profile_id = $1")
        .bind::<Text, _>(id.as_str())
        .execute(&mut *deleting)
        .await
        .unwrap();
    let body = serde_json::from_value(json!({"name": "Bea"})).unwrap();
    let update = rig.service.update(&rig.ctx, id.as_str(), body);
    let commit = async {
        locks::until_one_waits_on(&rig.pg, &deleter).await;
        diesel::sql_query("COMMIT").execute(&mut *deleting).await.unwrap();
    };
    let (updated, ()) = tokio::join!(update, commit);
    assert_eq!(updated.unwrap_err().status, 404);
    assert_eq!(rig.service.get(&rig.ctx, id.as_str()).await.unwrap_err().status, 404);
}
