//! An organization delete, in one transaction: it locks the organization row, counts the rows that name the
//! organization, and deletes the organization only when there are none. Nothing an organization owns is ever
//! deleted with it, and no foreign key cascades (V38).

use ::organizations::registry::StoreError;
use diesel::QueryableByName;
use diesel::sql_types::{BigInt, Text};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use shared::OrgId;

use crate::diesel_be;

/// Every table with an `org_id`. The workspace-scoped tables are reached through `workspaces` and the keys, and an
/// endpoint's secrets and deliveries through `webhook_endpoints`, all of which name the organization, so an
/// organization none of these name owns nothing.
const OWNED: [&str; 7] = [
    "workspaces",
    "environments",
    "admin_keys",
    "api_keys",
    "environment_keys",
    "work_items",
    "webhook_endpoints",
];

#[derive(QueryableByName)]
struct Owned {
    #[diesel(sql_type = Text)]
    tbl: String,
    #[diesel(sql_type = BigInt)]
    n: i64,
}

pub(super) async fn organization(conn: &mut AsyncPgConnection, org: &OrgId) -> Result<(), StoreError> {
    conn.transaction::<_, diesel::result::Error, _>(async move |c| {
        // The row lock blocks an insert that names the organization (its foreign key check takes a key-share
        // lock) until this commits, so nothing is added after it is counted.
        let locked = diesel::sql_query("SELECT 1 FROM organizations WHERE org_id = $1 FOR UPDATE")
            .bind::<Text, _>(org.as_str())
            .execute(c)
            .await?;
        if locked == 0 {
            return Ok(Err(StoreError::NotFound(org.as_str().to_owned())));
        }
        let counts = OWNED
            .iter()
            .map(|t| format!("SELECT '{t}' AS tbl, count(*) AS n FROM {t} WHERE org_id = $1"))
            .collect::<Vec<_>>()
            .join(" UNION ALL ");
        let rows: Vec<Owned> = diesel::sql_query(counts).bind::<Text, _>(org.as_str()).load(c).await?;
        let left: Vec<(&'static str, i64)> = OWNED
            .iter()
            .filter_map(|t| rows.iter().find(|r| r.tbl == *t).filter(|r| r.n > 0).map(|r| (*t, r.n)))
            .collect();
        if !left.is_empty() {
            return Ok(Err(StoreError::NotEmpty(org.as_str().to_owned(), left)));
        }
        diesel::sql_query("DELETE FROM organizations WHERE org_id = $1")
            .bind::<Text, _>(org.as_str())
            .execute(c)
            .await?;
        Ok(Ok(()))
    })
    .await
    .map_err(diesel_be)?
}
