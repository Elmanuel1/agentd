//! An organization delete: one `DELETE` of the organization row. Every table that names an organization has a
//! foreign key to it with no cascade (V38), so Postgres refuses the delete while any row names it, and an insert
//! that names it waits on the deleted row's lock. Nothing an organization owns is ever deleted with it.

use ::organizations::registry::StoreError;
use diesel::result::{DatabaseErrorKind, Error};
use diesel::sql_types::Text;
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use shared::OrgId;

use crate::diesel_be;

#[tracing::instrument(
    skip_all,
    name = "store.postgres.entities::organizations::delete::organization",
    err(Debug, level = "debug")
)]
pub(super) async fn organization(conn: &mut AsyncPgConnection, org: &OrgId) -> Result<(), StoreError> {
    let deleted = diesel::sql_query("DELETE FROM organizations WHERE org_id = $1")
        .bind::<Text, _>(org.as_str())
        .execute(conn)
        .await;
    match deleted {
        Ok(0) => Err(StoreError::NotFound(org.as_str().to_owned())),
        Ok(_) => Ok(()),
        // The violation names the table of the first row found that still names the organization.
        Err(Error::DatabaseError(DatabaseErrorKind::ForeignKeyViolation, info)) => {
            let table = info.table_name().unwrap_or("a table").to_owned();
            Err(StoreError::NotEmpty(org.as_str().to_owned(), table))
        }
        Err(e) => Err(diesel_be(e)),
    }
}
