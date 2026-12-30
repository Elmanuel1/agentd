//! Connecting and pooling: the pool's size and wait, how a connection is
//! checked out, and the observer that watches every statement.

use std::sync::Arc;

use diesel::connection::Instrumentation;
use diesel_async::pooled_connection::deadpool::Pool as DieselPool;
use diesel_async::pooled_connection::{AsyncDieselConnectionManager, ManagerConfig, RecyclingMethod};
use diesel_async::{AsyncConnection, AsyncPgConnection};
use shared::ports::credentials::PasswordSource;

use crate::target::Target;
use crate::{DieselPgPool, PgBackend, PgError};

/// Watches the pool: every statement a connection runs, and every
/// connection that cannot be opened (no statement runs then).
pub trait PgObserver: Send + Sync {
    /// The observer of one new connection's statements.
    fn statements(&self) -> Box<dyn Instrumentation>;
    /// A pooled connection could not be opened.
    fn connect_failed(&self, error: &diesel::ConnectionError);
}

/// The pool's size, and how long a caller waits for a connection before the
/// request fails instead of queueing without end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolSettings {
    /// Connections per replica.
    pub max_size: usize,
    /// The longest wait for a free connection.
    pub wait: std::time::Duration,
}

impl Default for PoolSettings {
    fn default() -> Self {
        Self { max_size: 10, wait: std::time::Duration::from_secs(5) }
    }
}

impl PgBackend {
    /// Connect using `database_url` (or `DATABASE_URL`), pooled with the
    /// default [`PoolSettings`].
    #[tracing::instrument(skip_all, name = "store.postgres.pool::connect", err(Debug, level = "debug"))]
    pub async fn connect(database_url: &str) -> Result<Self, PgError> {
        Self::connect_with(database_url, PoolSettings::default()).await
    }

    /// Connect using `database_url`, pooled as `settings` says.
    #[tracing::instrument(skip_all, name = "store.postgres.pool::connect_with", err(Debug, level = "debug"))]
    pub async fn connect_with(database_url: &str, settings: PoolSettings) -> Result<Self, PgError> {
        Self::connect_as(database_url, settings, None, None).await
    }

    /// [`Self::connect_with`], with `observe` watching the pool.
    #[tracing::instrument(
        skip_all,
        name = "store.postgres.pool::connect_observed",
        err(Debug, level = "debug")
    )]
    pub async fn connect_observed(
        database_url: &str,
        settings: PoolSettings,
        observe: Arc<dyn PgObserver>,
    ) -> Result<Self, PgError> {
        Self::connect_as(database_url, settings, Some(observe), None).await
    }

    /// Connect using `database_url`, pooled as `settings` says, with `observe`
    /// watching the pool and each new connection logging in with the password
    /// `password` mints for it, when they are given.
    #[tracing::instrument(skip_all, name = "store.postgres.pool::connect_as", err(Debug, level = "debug"))]
    pub async fn connect_as(
        database_url: &str,
        settings: PoolSettings,
        observe: Option<Arc<dyn PgObserver>>,
        password: Option<Arc<dyn PasswordSource>>,
    ) -> Result<Self, PgError> {
        let target = Arc::new(Target::parse(database_url, password)?);
        let mut config = manager_config();
        let pooled = target.clone();
        config.custom_setup = Box::new(move |_| {
            let target = pooled.clone();
            let observe = observe.clone();
            Box::pin(async move {
                let mut conn = target.establish().await.inspect_err(|e| {
                    if let Some(observe) = &observe {
                        observe.connect_failed(e);
                    }
                })?;
                if let Some(observe) = &observe {
                    conn.set_instrumentation(observe.statements());
                }
                Ok(conn)
            })
        });
        Self::pool(AsyncDieselConnectionManager::new_with_config(database_url, config), settings, target)
    }

    fn pool(
        manager: AsyncDieselConnectionManager<AsyncPgConnection>,
        settings: PoolSettings,
        target: Arc<Target>,
    ) -> Result<Self, PgError> {
        let inner = DieselPool::builder(manager)
            .max_size(settings.max_size)
            .wait_timeout(Some(settings.wait))
            // Opening or recycling a connection counts against the same bound,
            // so a stalled database cannot hold a checkout past it.
            .create_timeout(Some(settings.wait))
            .recycle_timeout(Some(settings.wait))
            .runtime(deadpool::Runtime::Tokio1)
            .build()
            .map_err(|e| PgError::Connect(e.to_string()))?;
        Ok(Self { diesel: DieselPgPool::new(inner, settings.wait), target })
    }
}

/// Checkout without a test query: the default (`Verified`) runs `SELECT 1`
/// on every checkout, a round trip per store call. A connection that broke
/// while idle fails on its first statement instead.
fn manager_config() -> ManagerConfig<AsyncPgConnection> {
    let mut config = ManagerConfig::default();
    config.recycling_method = RecyclingMethod::Fast;
    config
}
