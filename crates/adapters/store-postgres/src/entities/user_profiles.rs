//! `UserProfilesStore` on Postgres via Diesel, scoped to the organization.

use ::user_profiles::store::{Change, NativeUserProfilesStore, StoreError};
use ::user_profiles::types::{OrderBy, UserProfile, UserProfileId, UserProfileList};
use chrono::{DateTime, Utc};
use diesel::dsl::sql;
use diesel::sql_types::{Bool, Nullable, Text};
use diesel::{ExpressionMethods, OptionalExtension, QueryDsl};
use diesel_async::{AsyncConnection, RunQueryDsl};
use shared::{Order, OrgId};

use crate::schema::user_profiles;
use crate::{PgBackend, diesel_be, parse_doc, pool_be, to_doc};

/// A name with its ASCII letters in lower case, as live sorts names.
const NAME: &str =
    "translate(name, 'ABCDEFGHIJKLMNOPQRSTUVWXYZ', 'abcdefghijklmnopqrstuvwxyz') COLLATE \"C\"";

/// Postgres-backed user profiles store (Diesel).
#[derive(Debug, Clone)]
pub struct PgUserProfilesStore {
    backend: PgBackend,
}

impl PgUserProfilesStore {
    /// Wrap a backend.
    pub fn new(backend: PgBackend) -> Self {
        Self { backend }
    }
}

#[derive(diesel::Insertable)]
#[diesel(table_name = user_profiles)]
struct NewUserProfile {
    org_id: String,
    user_profile_id: String,
    name: Option<String>,
    created_at: DateTime<Utc>,
    doc: serde_json::Value,
}

impl NativeUserProfilesStore for PgUserProfilesStore {
    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::user_profiles::insert",
        err(Debug, level = "debug")
    )]
    async fn insert(&self, org: &OrgId, profile: UserProfile) -> Result<(), StoreError> {
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        diesel::insert_into(user_profiles::table)
            .values(NewUserProfile {
                org_id: org.as_str().to_owned(),
                user_profile_id: profile.id.as_str().to_owned(),
                name: profile.name.clone(),
                created_at: profile.created_at.as_datetime(),
                doc: to_doc(&profile)?,
            })
            .execute(&mut conn)
            .await
            .map_err(diesel_be)?;
        Ok(())
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::user_profiles::get",
        err(Debug, level = "debug")
    )]
    async fn get(&self, org: &OrgId, id: &UserProfileId) -> Result<UserProfile, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let doc: Option<serde_json::Value> = user_profiles::table
            .find((org.as_str(), id.as_str()))
            .select(user_profiles::doc)
            .first(&mut conn)
            .await
            .optional()
            .map_err(diesel_be)?;
        parse_doc(doc.ok_or(StoreError::NotFound)?)
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::user_profiles::update",
        err(Debug, level = "debug")
    )]
    async fn update(
        &self,
        org: &OrgId,
        id: &UserProfileId,
        change: Change,
    ) -> Result<UserProfile, StoreError> {
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        conn.transaction::<_, diesel::result::Error, _>(async move |c| {
            let row = user_profiles::table.find((org.as_str(), id.as_str()));
            let stored: Option<serde_json::Value> =
                row.select(user_profiles::doc).for_update().first(c).await.optional()?;
            let changed = stored
                .ok_or(StoreError::NotFound)
                .and_then(parse_doc)
                .and_then(|profile| change(profile).map_err(StoreError::Refused))
                .and_then(|profile| to_doc(&profile).map(|doc| (profile, doc)));
            let (profile, doc) = match changed {
                Ok(changed) => changed,
                Err(e) => return Ok(Err(e)),
            };
            diesel::update(row)
                .set((user_profiles::name.eq(&profile.name), user_profiles::doc.eq(doc)))
                .execute(c)
                .await?;
            Ok(Ok(profile))
        })
        .await
        .map_err(diesel_be)?
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::user_profiles::delete",
        err(Debug, level = "debug")
    )]
    async fn delete(&self, org: &OrgId, id: &UserProfileId) -> Result<(), StoreError> {
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        let deleted = diesel::delete(user_profiles::table.find((org.as_str(), id.as_str())))
            .execute(&mut conn)
            .await
            .map_err(diesel_be)?;
        if deleted == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::user_profiles::list",
        err(Debug, level = "debug")
    )]
    async fn list(&self, org: &OrgId, list: &UserProfileList) -> Result<Vec<UserProfile>, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let query = user_profiles::table
            .filter(user_profiles::org_id.eq(org.as_str()))
            .select(user_profiles::doc)
            .limit(list.page.fetch_limit())
            .offset(list.page.sql_offset())
            .into_boxed();
        let (created, id) = (user_profiles::created_at, user_profiles::user_profile_id);
        let unnamed = sql::<Bool>("name IS NULL");
        let name = sql::<Nullable<Text>>(NAME);
        let query = match (list.order_by, list.order) {
            (OrderBy::CreatedAt, Order::Desc) => query.order((created.desc(), id.desc())),
            (OrderBy::CreatedAt, Order::Asc) => query.order((created.asc(), id.asc())),
            (OrderBy::Name, Order::Desc) => query.order((unnamed, name.desc(), id.desc())),
            (OrderBy::Name, Order::Asc) => query.order((unnamed, name.asc(), id.asc())),
        };
        let docs: Vec<serde_json::Value> = query.load(&mut conn).await.map_err(diesel_be)?;
        docs.into_iter().map(parse_doc).collect()
    }
}
