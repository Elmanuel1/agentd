//! agentd — the Managed-Agents-compatible control plane.
//!
//! Boot: read [`Config`] from the environment, connect the backends it
//! selects, assemble the app, and serve. `agentd keys …`, `agentd
//! admin-keys …` and `agentd environment-keys …` manage keys, and `agentd
//! vault-secrets tag|reseal` maintains vault secrets, instead ([`api::cli`]). Records and blobs live
//! in Postgres and object storage. Every replica's event streams read the log,
//! signalled through Valkey (`AGENTD_VALKEY_URL`), and every replica claims
//! due schedules from Postgres.

// Every operation's span wraps its future, which deepens the main future's type.
#![recursion_limit = "256"]

use std::process::ExitCode;

use api::{AppState, Backends, Config, build_router};

#[tokio::main]
async fn main() -> ExitCode {
    // No subscriber exists before the config is read, so a bad config goes
    // to stderr.
    let config = match Config::from_lookup(|var| std::env::var(var).ok()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("invalid configuration: {e}");
            return ExitCode::FAILURE;
        }
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        None => {}
        Some((cmd, rest)) if cmd == "keys" => return api::cli::keys(&config, rest).await,
        Some((cmd, rest)) if cmd == "admin-keys" => {
            return api::cli::admin_keys::admin_keys(&config, rest).await;
        }
        Some((cmd, rest)) if cmd == "environment-keys" => {
            return api::cli::environment_keys::environment_keys(&config, rest).await;
        }
        Some((cmd, rest)) if cmd == "organization" => {
            return api::cli::organization::organization(&config, rest).await;
        }
        Some((cmd, rest)) if cmd == "vault-secrets" => {
            return api::cli::vault_secrets::vault_secrets(&config, rest).await;
        }
        Some((cmd, rest)) if cmd == "webhook-endpoints" => {
            return api::cli::webhook_endpoints::webhook_endpoints(&config, rest).await;
        }
        Some(_) => {
            let cli = api::cli::USAGE;
            let (env, vault) = (api::cli::environment_keys::USAGE, api::cli::vault_secrets::USAGE);
            let org = api::cli::organization::USAGE;
            let hooks = api::cli::webhook_endpoints::USAGE;
            eprintln!("{org}\n{cli}\n{env}\n{vault}\n{hooks}");
            return ExitCode::FAILURE;
        }
    }
    let _telemetry = match api::telemetry::init(&config.telemetry) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("telemetry: {e}");
            return ExitCode::FAILURE;
        }
    };
    let region = config.bedrock.as_ref().map(|b| b.region.clone());
    drop(engine::model::price_feed::spawn(config.model_prices_url.clone(), region));
    drop(engine::model::openrouter_list::spawn(&config.agent_loop.model_base_url));
    if config.cloud_swap_misses_secrets() {
        tracing::warn!(
            "AGENTD_SECRETS is postgres and AGENTD_RUNTIME_KEYS is set: the cloud egress swap reads only aws_sm \
             or aws_ssm, so environment_variable credentials in cloud sessions are not swapped"
        );
    }
    let backends = match Backends::from_config(&config).await {
        Ok(b) => b,
        Err(e) => {
            tracing::error!(error = %e, "backend connect failed");
            return ExitCode::FAILURE;
        }
    };
    let app = match AppState::build(backends) {
        Ok(state) => build_router(state),
        Err(e) => {
            tracing::error!(error = %e, "module assembly failed");
            return ExitCode::FAILURE;
        }
    };
    let listener = match tokio::net::TcpListener::bind(&config.addr).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!(error = %e, addr = %config.addr, "bind failed");
            return ExitCode::FAILURE;
        }
    };
    tracing::info!(addr = %config.addr, "agentd listening");
    let stopping = std::sync::Arc::new(tokio::sync::Notify::new());
    let signal = stopping.clone();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        shutdown().await;
        signal.notify_one();
    });
    // An open event stream never ends on its own, so draining is capped;
    // past it the streams are dropped and the telemetry still flushes.
    let drained = async {
        stopping.notified().await;
        tokio::time::sleep(DRAIN).await;
        tracing::warn!(seconds = DRAIN.as_secs(), "drain timed out; closing open streams");
    };
    tokio::select! {
        served = server => {
            if let Err(e) = served {
                tracing::error!(error = %e, "server error");
                return ExitCode::FAILURE;
            }
        }
        () = drained => {}
    }
    ExitCode::SUCCESS
}

/// How long in-flight requests get to finish after a shutdown signal.
const DRAIN: std::time::Duration = std::time::Duration::from_secs(10);

/// SIGTERM or Ctrl-C: stop accepting, finish in-flight requests, then return
/// so the telemetry guard flushes the last spans, logs and metrics.
#[tracing::instrument(skip_all, name = "api.shutdown")]
async fn shutdown() {
    let interrupt = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
    tracing::info!("agentd shutting down");
}
