//! `EnvironmentsStore` on Postgres via Diesel — org-scoped CRUD.

use ::environments::store::{NativeEnvironmentsStore, StoreError};
use ::environments::types::{Environment, EnvironmentId};
use chrono::{DateTime, Utc};
use diesel::{ExpressionMethods, OptionalExtension, QueryDsl};
use diesel_async::RunQueryDsl;
use shared::{OrgId, Pagination};

use crate::schema::environments;
use crate::{PgBackend, diesel_be, enum_str, parse_doc, pool_be, to_doc};

/// Postgres-backed environments store (Diesel).
#[derive(Debug, Clone)]
pub struct PgEnvironmentsStore {
    backend: PgBackend,
}

impl PgEnvironmentsStore {
    /// Wrap a backend.
    pub fn new(backend: PgBackend) -> Self {
        Self { backend }
    }
}

#[derive(diesel::Insertable)]
#[diesel(table_name = environments)]
struct NewEnvironment {
    org_id: String,
    environment_id: String,
    name: String,
    state: String,
    created_at: DateTime<Utc>,
    doc: serde_json::Value,
}

impl NativeEnvironmentsStore for PgEnvironmentsStore {
    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::environments::insert",
        err(Debug, level = "debug")
    )]
    async fn insert(&self, org: &OrgId, env: Environment) -> Result<(), StoreError> {
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        diesel::insert_into(environments::table)
            .values(NewEnvironment {
                org_id: org.as_str().to_owned(),
                environment_id: env.id.as_str().to_owned(),
                name: env.name.clone(),
                state: enum_str(&env.state),
                created_at: env.created_at.as_datetime(),
                doc: to_doc(&env)?,
            })
            .execute(&mut conn)
            .await
            .map_err(diesel_be)?;
        Ok(())
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::environments::get",
        err(Debug, level = "debug")
    )]
    async fn get(&self, org: &OrgId, id: &EnvironmentId) -> Result<Environment, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let doc: Option<serde_json::Value> = environments::table
            .filter(environments::org_id.eq(org.as_str()))
            .filter(environments::environment_id.eq(id.as_str()))
            .select(environments::doc)
            .first(&mut conn)
            .await
            .optional()
            .map_err(diesel_be)?;
        parse_doc(doc.ok_or(StoreError::NotFound)?)
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::environments::replace",
        err(Debug, level = "debug")
    )]
    async fn replace(&self, org: &OrgId, env: Environment) -> Result<(), StoreError> {
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        let doc = to_doc(&env)?;
        let affected = diesel::update(
            environments::table
                .filter(environments::org_id.eq(org.as_str()))
                .filter(environments::environment_id.eq(env.id.as_str())),
        )
        .set((
            environments::name.eq(&env.name),
            environments::state.eq(enum_str(&env.state)),
            environments::doc.eq(doc),
        ))
        .execute(&mut conn)
        .await
        .map_err(diesel_be)?;
        if affected == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::environments::delete",
        err(Debug, level = "debug")
    )]
    async fn delete(&self, org: &OrgId, id: &EnvironmentId) -> Result<Environment, StoreError> {
        // Single round-trip: delete and return the row in one statement.
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        let doc: Option<serde_json::Value> = diesel::delete(
            environments::table
                .filter(environments::org_id.eq(org.as_str()))
                .filter(environments::environment_id.eq(id.as_str())),
        )
        .returning(environments::doc)
        .get_result(&mut conn)
        .await
        .optional()
        .map_err(diesel_be)?;
        parse_doc(doc.ok_or(StoreError::NotFound)?)
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::environments::list",
        err(Debug, level = "debug")
    )]
    async fn list(
        &self,
        org: &OrgId,
        include_archived: bool,
        page: &Pagination,
    ) -> Result<Vec<Environment>, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let mut query = environments::table.filter(environments::org_id.eq(org.as_str())).into_boxed();
        if !include_archived {
            query = query.filter(environments::state.eq("active"));
        }
        let docs: Vec<serde_json::Value> = query
            .order((environments::created_at.desc(), environments::environment_id.desc()))
            .select(environments::doc)
            .limit(page.fetch_limit())
            .offset(page.sql_offset())
            .load(&mut conn)
            .await
            .map_err(diesel_be)?;
        docs.into_iter().map(parse_doc).collect()
    }
}
