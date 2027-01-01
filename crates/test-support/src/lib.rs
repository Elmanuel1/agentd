//! test-support: in-memory fakes of agentd's security ports, for tests only.
//! This crate is a dev-dependency of the crates that test against it and is
//! never a dependency of the binary, so no configuration can select a fake.

use std::collections::{BTreeMap, HashMap};

mod scenarios;
mod tls;
pub use scenarios::{Scenario, user_profile_scenarios};
pub use tls::TlsFront;

use async_trait::async_trait;
use parking_lot::Mutex;
use shared::ports::keys::{AdminKeySource, EnvironmentGrant, EnvironmentKeySource, KeyError, KeySource};
use shared::ports::secrets::{ExposeSecret, Page, SecretError, SecretKey, SecretStore, SecretString, Stored};
use shared::{AdminContext, AuthContext, OrgId, WorkspaceId};

/// Secrets held in memory, by key, with the keys put as `environment_variable` credentials'.
#[derive(Debug, Default)]
pub struct MemorySecretStore(
    Mutex<BTreeMap<String, SecretString>>,
    Mutex<std::collections::BTreeSet<String>>,
    std::sync::atomic::AtomicUsize,
);

impl MemorySecretStore {
    /// How many secrets have been read.
    pub fn reads(&self) -> usize {
        self.2.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether `key`'s secret was put as an `environment_variable` credential's, which AWS tags.
    pub fn tagged(&self, key: &SecretKey) -> bool {
        self.1.lock().contains(&key.to_string())
    }

    /// The value at `key`, as the store holds it.
    pub fn exposed(&self, key: &SecretKey) -> Option<String> {
        self.0.lock().get(&key.to_string()).map(|s| s.expose_secret().to_owned())
    }

    /// How many secrets the store holds.
    pub fn len(&self) -> usize {
        self.0.lock().len()
    }

    /// Whether the store holds none.
    pub fn is_empty(&self) -> bool {
        self.0.lock().is_empty()
    }
}

#[async_trait]
impl SecretStore for MemorySecretStore {
    async fn put(&self, key: &SecretKey, secret: &SecretString) -> Result<(), SecretError> {
        if key.is_environment_variable() {
            self.1.lock().insert(key.to_string());
        }
        self.0.lock().insert(key.to_string(), secret.clone());
        Ok(())
    }

    async fn get(&self, key: &SecretKey) -> Result<SecretString, SecretError> {
        self.2.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.0.lock().get(&key.to_string()).cloned().ok_or_else(|| SecretError::NotFound(key.to_string()))
    }

    async fn delete(&self, key: &SecretKey) -> Result<(), SecretError> {
        self.0.lock().remove(&key.to_string());
        Ok(())
    }

    async fn list(&self, _after: Option<String>) -> Result<Page<SecretKey>, SecretError> {
        let written_at =
            shared::Timestamp::from_unix(0, 0).ok_or_else(|| SecretError::Backend("epoch".into()))?;
        let keys: Vec<String> = self.0.lock().keys().cloned().collect();
        let items =
            keys.iter().filter_map(|k| k.parse().ok()).map(|key| Stored { key, written_at }).collect();
        Ok(Page { items, next: None })
    }
}

/// API keys registered in memory.
#[derive(Debug, Default)]
pub struct StaticKeySource(HashMap<String, AuthContext>);

impl StaticKeySource {
    /// Accept `key` for `org` and `workspace`, as `api_key_id`.
    pub fn register(&mut self, key: &str, org: &str, workspace: &str, api_key_id: &str) {
        let ctx = AuthContext {
            org: OrgId::new(org),
            workspace: WorkspaceId::new(workspace),
            api_key_id: api_key_id.to_owned(),
        };
        self.0.insert(key.to_owned(), ctx);
    }
}

#[async_trait]
impl KeySource for StaticKeySource {
    async fn resolve(&self, key: &str) -> Result<Option<AuthContext>, KeyError> {
        Ok(self.0.get(key).cloned())
    }
}

/// Admin keys registered in memory.
#[derive(Debug, Default)]
pub struct StaticAdminKeys(HashMap<String, AdminContext>);

impl StaticAdminKeys {
    /// Accept `key` for `org`, as `admin_key_id`.
    pub fn register(&mut self, key: &str, org: &str, admin_key_id: &str) {
        let ctx = AdminContext { org: OrgId::new(org), admin_key_id: admin_key_id.to_owned() };
        self.0.insert(key.to_owned(), ctx);
    }
}

#[async_trait]
impl AdminKeySource for StaticAdminKeys {
    async fn resolve(&self, key: &str) -> Result<Option<AdminContext>, KeyError> {
        Ok(self.0.get(key).cloned())
    }
}

/// No environment keys: every one is unknown.
#[derive(Debug, Default)]
pub struct NoEnvironmentKeys;

#[async_trait]
impl EnvironmentKeySource for NoEnvironmentKeys {
    async fn resolve(&self, _: &str) -> Result<Option<EnvironmentGrant>, KeyError> {
        Ok(None)
    }
}

/// Every page of `store`'s listing.
pub async fn all_pages(store: &(impl SecretStore + ?Sized)) -> Result<Vec<Stored<SecretKey>>, SecretError> {
    let (mut all, mut after) = (vec![], None);
    loop {
        let page = store.list(after).await?;
        all.extend(page.items);
        after = page.next;
        if after.is_none() {
            return Ok(all);
        }
    }
}

/// Price every model from the pinned copy of LiteLLM's list, as a replica that
/// has read it does.
pub fn install_prices() {
    let list = include_str!("../../../conformance/fixtures/model-prices.json");
    if let Ok(list) = serde_json::from_str(list) {
        shared::prices::install(shared::prices::Feed::parse(&list, None));
    }
}

/// Held beside a test's own subscriber, keeps spans on for it. With one subscriber alive, tracing asks only the
/// thread that first reaches a span, and turns the span off for every thread when that one has none.
pub fn spans_on() -> tracing::Dispatch {
    tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default())
}

/// The log lines this thread writes while the guard [`capture`](Self::capture) gives is held.
#[derive(Clone, Debug, Default)]
pub struct LogLines(std::sync::Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogLines {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl LogLines {
    /// Keep this thread's lines at DEBUG and above.
    pub fn capture() -> (Self, tracing::subscriber::DefaultGuard) {
        let lines = Self::default();
        let writer = lines.clone();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(move || writer.clone())
            .finish();
        (lines, tracing::subscriber::set_default(subscriber))
    }

    /// Everything written, as JSON lines.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock()).into_owned()
    }

    /// The lines whose message holds `message`: each one's fields, with its `level` among them.
    pub fn holding(&self, message: &str) -> Vec<serde_json::Value> {
        let lines = self.text();
        let parsed = lines.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok());
        let fields = parsed.filter_map(|mut line| {
            let level = line.get_mut("level")?.take();
            let mut fields = line.get_mut("fields")?.take();
            fields.as_object_mut()?.insert("level".into(), level);
            Some(fields)
        });
        let said = |f: &serde_json::Value| f.get("message")?.as_str().map(|m| m.contains(message));
        fields.filter(|f| said(f).unwrap_or_default()).collect()
    }
}
