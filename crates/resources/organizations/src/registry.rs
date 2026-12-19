//! The organization rows: made by `agentd organization create`, and removed by `agentd organization delete`
//! only once they own nothing.

use std::future::Future;

use shared::ports::BoxFuture;
use shared::{Id, OrgId, Resource};

/// Marker for generated `org_…` ids.
#[derive(Debug, Clone, Copy)]
pub struct OrganizationResource;
impl Resource for OrganizationResource {
    const PREFIX: &'static str = "org";
    const LABEL: &'static str = "organization";
}

/// A new organization's id: `requested` as given, else a generated `org_…` id.
pub fn new_id(requested: Option<&str>) -> OrgId {
    requested.map_or_else(|| OrgId::new(Id::<OrganizationResource>::generate().as_str()), OrgId::new)
}

/// Store-level errors.
#[derive(Debug, Clone, thiserror::Error)]
pub enum StoreError {
    /// An organization with this id exists already.
    #[error("organization {0} already exists")]
    Exists(String),
    /// No organization has this id.
    #[error("no organization {0}")]
    NotFound(String),
    /// The organization still owns rows, counted by table; nothing was deleted.
    #[error("organization {0} still owns {list}: nothing was deleted", list = owned(.1))]
    NotEmpty(String, Vec<(&'static str, i64)>),
    /// The backing store failed (infrastructure error).
    #[error("store backend: {0}")]
    Backend(#[source] shared::BackendError),
}

fn owned(left: &[(&'static str, i64)]) -> String {
    left.iter().map(|(table, n)| format!("{n} {table}")).collect::<Vec<_>>().join(", ")
}

/// Persistence port for organizations.
pub trait OrganizationsStore: Send + Sync {
    fn create<'a>(&'a self, org: &'a OrgId) -> BoxFuture<'a, Result<(), StoreError>>;
    /// Delete `org` when it owns no row; otherwise delete nothing and name what it owns.
    fn delete<'a>(&'a self, org: &'a OrgId) -> BoxFuture<'a, Result<(), StoreError>>;
}

/// What an adapter implements to provide [`OrganizationsStore`]; the methods are documented there.
pub trait NativeOrganizationsStore: Send + Sync {
    fn create(&self, org: &OrgId) -> impl Future<Output = Result<(), StoreError>> + Send;
    fn delete(&self, org: &OrgId) -> impl Future<Output = Result<(), StoreError>> + Send;
}

impl<T: NativeOrganizationsStore> OrganizationsStore for T {
    fn create<'a>(&'a self, org: &'a OrgId) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(NativeOrganizationsStore::create(self, org))
    }
    fn delete<'a>(&'a self, org: &'a OrgId) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(NativeOrganizationsStore::delete(self, org))
    }
}
