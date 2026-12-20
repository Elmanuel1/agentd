//! An organization delete, in one transaction: its workspace-scoped rows, a schedule delete in the
//! outbox for each deployment not archived, its org-scoped rows, then the organization row. No
//! foreign key cascades, so each table is emptied by a statement here, every row before the rows it
//! names.

use ::organizations::registry::{Removed, StoreError};
use diesel::QueryableByName;
use diesel::sql_types::{Array, Bool, Text};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use shared::OrgId;
use shared::ports::secrets::SecretKey;
use shared::ports::{FireTarget, ScheduleChange};

use crate::diesel_be;
use crate::entities::blob_keys;
use crate::entities::schedules::outbox;

/// The workspace-scoped tables with nothing outside Postgres to remove.
const PLAIN: [&str; 14] = [
    "agents",
    "deployment_runs",
    "vaults",
    "skills",
    "memory_stores",
    "memories",
    "session_events",
    "sessions",
    "dream_runs",
    "loop_steps",
    "mcp_connections",
    "schedules",
    "fire_claims",
    "vault_secrets",
];

#[derive(QueryableByName)]
struct One {
    #[diesel(sql_type = Text)]
    a: String,
}

#[derive(QueryableByName)]
struct Three {
    #[diesel(sql_type = Text)]
    a: String,
    #[diesel(sql_type = Text)]
    b: String,
    #[diesel(sql_type = Text)]
    c: String,
}

#[derive(QueryableByName)]
struct MemoryVersion {
    #[diesel(sql_type = Text)]
    a: String,
    #[diesel(sql_type = Text)]
    b: String,
    #[diesel(sql_type = Text)]
    c: String,
    #[diesel(sql_type = Bool)]
    has_blob: bool,
}

pub(super) async fn organization(conn: &mut AsyncPgConnection, org: &OrgId) -> Result<Removed, StoreError> {
    conn.transaction::<_, diesel::result::Error, _>(async move |c| {
        // Precondition: the row lock blocks a key insert for this org (its foreign key check takes
        // a key-share lock) until the delete commits, so no workspace is named after it is read.
        let locked: Vec<One> =
            diesel::sql_query("SELECT org_id AS a FROM organizations WHERE org_id = $1 FOR UPDATE")
                .bind::<Text, _>(org.as_str())
                .load(c)
                .await?;
        if locked.is_empty() {
            return Ok(Err(StoreError::NotFound(org.as_str().to_owned())));
        }
        let workspaces: Vec<String> = diesel::sql_query(
            "SELECT workspace_id AS a FROM workspaces WHERE org_id = $1
             UNION SELECT workspace_id FROM api_keys WHERE org_id = $1
             UNION SELECT workspace_id FROM environment_keys WHERE org_id = $1",
        )
        .bind::<Text, _>(org.as_str())
        .load::<One>(c)
        .await?
        .into_iter()
        .map(|r| r.a)
        .collect();
        let mut removed = rows(c, workspaces).await?;
        // The endpoints' row locks hold off a secret or delivery written for one of them (each locks or
        // key-shares its endpoint) until the delete commits, as an endpoint's own delete does. They are taken
        // after the workspace rows: a credential's archive locks its row and then key-shares the endpoint for
        // its delivery, so locking the endpoints first would deadlock with it.
        diesel::sql_query("SELECT endpoint_id FROM webhook_endpoints WHERE org_id = $1 FOR UPDATE")
            .bind::<Text, _>(org.as_str())
            .execute(c)
            .await?;
        removed.rows.extend(org_scoped(c, org).await?);
        diesel::sql_query("DELETE FROM organizations WHERE org_id = $1")
            .bind::<Text, _>(org.as_str())
            .execute(c)
            .await?;
        Ok(Ok(removed))
    })
    .await
    .map_err(diesel_be)?
}

/// Delete every workspace-scoped row of `workspaces`, keeping what lives outside Postgres.
async fn rows(c: &mut AsyncPgConnection, workspaces: Vec<String>) -> Result<Removed, diesel::result::Error> {
    let deployments: Vec<Three> = in_workspaces(
        c,
        "DELETE FROM deployments WHERE workspace_id = ANY($1)
         RETURNING deployment_id AS a, status AS b, ''::text AS c",
        &workspaces,
    )
    .await?;
    let schedule_deletes: Vec<ScheduleChange> = deployments
        .iter()
        .filter(|r| r.b != "archived")
        .map(|r| ScheduleChange::Delete { target: FireTarget::new(deployments::fire::KIND, r.a.clone()) })
        .collect();
    outbox::record(c, &schedule_deletes).await?;
    let dreams: Vec<Three> = in_workspaces(
        c,
        "DELETE FROM dreams WHERE workspace_id = ANY($1) RETURNING dream_id AS a, status AS b, ''::text AS c",
        &workspaces,
    )
    .await?;
    let credentials: Vec<Three> = in_workspaces(
        c,
        "DELETE FROM credentials WHERE workspace_id = ANY($1)
         RETURNING workspace_id AS a, vault_id AS b, credential_id AS c",
        &workspaces,
    )
    .await?;
    let files: Vec<Three> = in_workspaces(
        c,
        "DELETE FROM files WHERE workspace_id = ANY($1) RETURNING workspace_id AS a, file_id AS b, ''::text AS c",
        &workspaces,
    )
    .await?;
    let skill_versions: Vec<Three> = in_workspaces(
        c,
        "DELETE FROM skill_versions WHERE workspace_id = ANY($1)
         RETURNING workspace_id AS a, skill_id AS b, doc->>'id' AS c",
        &workspaces,
    )
    .await?;
    let memory_versions: Vec<MemoryVersion> = in_workspaces(
        c,
        "DELETE FROM memory_versions WHERE workspace_id = ANY($1)
         RETURNING workspace_id AS a, store_id AS b, version_id AS c, has_blob",
        &workspaces,
    )
    .await?;
    let mut counts = vec![
        ("deployments", len(&deployments)),
        ("dreams", len(&dreams)),
        ("credentials", len(&credentials)),
        ("files", len(&files)),
        ("skill_versions", len(&skill_versions)),
        ("memory_versions", len(&memory_versions)),
    ];
    for table in PLAIN {
        let n = diesel::sql_query(format!("DELETE FROM {table} WHERE workspace_id = ANY($1)"))
            .bind::<Array<Text>, _>(&workspaces)
            .execute(c)
            .await?;
        counts.push((table, u64::try_from(n).unwrap_or(u64::MAX)));
    }
    let secrets = credentials.iter().filter_map(|r| SecretKey::new(&r.a, &r.b, &r.c).ok()).collect();
    let blobs = files
        .iter()
        .map(|r| blob_keys::file(&r.a, &r.b))
        .chain(skill_versions.iter().map(|r| blob_keys::skill_version(&r.a, &r.b, &r.c)))
        .chain(
            memory_versions
                .iter()
                .filter(|r| r.has_blob)
                .map(|r| blob_keys::memory_version(&r.a, &r.b, &r.c)),
        )
        .collect();
    let dreams = dreams
        .into_iter()
        .filter(|r| r.b != "archived")
        .map(|r| FireTarget::new(dreams::fire::KIND, r.a))
        .collect();
    Ok(Removed { workspaces, rows: counts, secrets, blobs, dreams })
}

/// The org-scoped tables, each emptied of the organization's rows before the table its rows name.
const ORG_SCOPED: [(&str, &str); 9] = [
    (
        "webhook_deliveries",
        "DELETE FROM webhook_deliveries WHERE endpoint_key IN
         (SELECT endpoint_id FROM webhook_endpoints WHERE org_id = $1)",
    ),
    (
        "webhook_endpoint_secrets",
        "DELETE FROM webhook_endpoint_secrets WHERE endpoint_id IN
         (SELECT endpoint_id FROM webhook_endpoints WHERE org_id = $1)",
    ),
    ("webhook_endpoints", "DELETE FROM webhook_endpoints WHERE org_id = $1"),
    ("work_items", "DELETE FROM work_items WHERE org_id = $1"),
    ("environment_keys", "DELETE FROM environment_keys WHERE org_id = $1"),
    ("api_keys", "DELETE FROM api_keys WHERE org_id = $1"),
    ("admin_keys", "DELETE FROM admin_keys WHERE org_id = $1"),
    ("environments", "DELETE FROM environments WHERE org_id = $1"),
    ("workspaces", "DELETE FROM workspaces WHERE org_id = $1"),
];

/// Delete `org`'s org-scoped rows.
async fn org_scoped(
    c: &mut AsyncPgConnection,
    org: &OrgId,
) -> Result<Vec<(&'static str, u64)>, diesel::result::Error> {
    let mut counts = Vec::with_capacity(ORG_SCOPED.len());
    for (table, sql) in ORG_SCOPED {
        let n = diesel::sql_query(sql).bind::<Text, _>(org.as_str()).execute(c).await?;
        counts.push((table, u64::try_from(n).unwrap_or(u64::MAX)));
    }
    Ok(counts)
}

async fn in_workspaces<T: QueryableByName<diesel::pg::Pg> + Send + 'static>(
    c: &mut AsyncPgConnection,
    sql: &str,
    workspaces: &[String],
) -> Result<Vec<T>, diesel::result::Error> {
    diesel::sql_query(sql).bind::<Array<Text>, _>(workspaces).load(c).await
}

fn len<T>(rows: &[T]) -> u64 {
    u64::try_from(rows.len()).unwrap_or(u64::MAX)
}
