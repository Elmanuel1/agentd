//! The loop workers of a `loop` or `all` replica: the model providers whose
//! keys are set (`AGENTD_ANTHROPIC_API_KEY`, `AGENTD_OPENROUTER_API_KEY`) or
//! whose region is (`AGENTD_BEDROCK_REGION`), the
//! account-wide budget, and the worker pool.

use std::sync::Arc;

use engine::model::budget::{ModelBudget, Unlimited};
use engine::model::retry::Retry;
use engine::model::{ModelRouter, ProviderConfig};
use engine::worker::{Loop, Models, Settings, Stores as LoopStores};
use model_bedrock::BedrockModel;
use sessions::signals::Signals;
use shared::ports::secrets::{ExposeSecret, SecretString};
use signals_valkey::{Valkey, ValkeyBudget};

use files::FilesService;
use work::{WorkService, WorkTokens};

use crate::backends::{BootError, Stores, SystemKeys};
use crate::config::Config;

mod mcp;

pub use mcp::mcp;

/// Start the loop workers `config` sets, over `stores`, their budget on `valkey`.
#[tracing::instrument(skip_all, name = "api.agent_loop::spawn", err(Debug, level = "debug"))]
pub async fn spawn(
    config: &Config,
    stores: &Stores,
    valkey: &Valkey,
    signals: Arc<dyn Signals>,
    system: &SystemKeys,
) -> Result<tokio::task::JoinHandle<()>, BootError> {
    let c = &config.agent_loop;
    let key = |k: &Option<SecretString>| k.as_ref().map(|k| k.expose_secret().to_owned());
    let providers = ProviderConfig {
        anthropic: key(&config.keys.anthropic).map(|k| (k, c.anthropic_base_url.clone())),
        openai_compat: key(&config.keys.openrouter).map(|k| (k, c.model_base_url.clone())),
    };
    let mut client = ModelRouter::from_config(&providers).map_err(BootError::Loop)?;
    if let Some(bedrock) = &config.bedrock {
        let model = BedrockModel::connect(bedrock).await.map_err(BootError::Loop)?;
        client = client.with_bedrock(Arc::new(model));
    }
    let budget: Arc<dyn ModelBudget> = match c.rpm.or(c.itpm) {
        Some(_) => Arc::new(ValkeyBudget::connect(valkey, c.rpm, c.itpm)),
        None => Arc::new(Unlimited),
    };
    let models = Models {
        client: Arc::new(client),
        retry: Retry { attempts: c.attempts, deadline: c.deadline, ..Retry::default() },
        budget,
        max_tokens: c.max_output_tokens,
        continuations: c.max_continuations,
        summarized_thinking: c.summarized_thinking,
        compaction: c.compaction,
    };
    let loop_stores = LoopStores {
        steps: stores.steps.clone(),
        sessions: stores.sessions.clone(),
        log: stores.session_events.clone(),
        work: Arc::new(WorkService::new(
            stores.work.clone(),
            WorkTokens::new(&system.work_tokens),
            system.api_base_url.clone(),
        )),
        files: Arc::new(FilesService::new(stores.files.clone())),
        skills: Arc::new(skills::SkillsService::new(stores.skills.clone(), stores.skill_versions.clone())),
        mcp: mcp(stores, shared::net::Guard::default()),
    };
    let settings = Settings {
        owner: format!("loop-{}", uuid::Uuid::new_v4()),
        lease: c.lease,
        per_workspace: c.per_workspace,
        memory_target: f64::from(c.memory_target) / 1000.0,
    };
    let agent_loop = Loop::new(loop_stores, models, signals, settings);
    // No built-in price or limit covers a model until the first list read ends.
    Ok(shared::task::detach(async move {
        shared::prices::reads::first().await;
        if let Err(e) = agent_loop.spawn().await {
            tracing::error!(error = %e, "loop: the workers stopped");
        }
    }))
}
