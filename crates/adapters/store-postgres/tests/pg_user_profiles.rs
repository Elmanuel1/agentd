//! User profiles over Postgres, through their service. Gated by `AGENTD_PG_TESTS`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod org;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ::organizations::registry::{OrganizationsStore, StoreError};
use diesel::sql_types::BigInt;
use diesel_async::RunQueryDsl;
use serde_json::{Value, json};
use shared::{AuthContext, ListQuery, OrgId, Page, Timestamp, WorkspaceId};
use store_postgres::{PgBackend, PgOrganizationsStore, PgUserProfilesStore};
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
