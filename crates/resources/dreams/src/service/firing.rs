//! One fire of a dream: what it proposes, reviews and writes.

use memory::types::{CreateMemoryRequest, UpdateMemoryRequest};
use shared::{ApiError, AuthContext, Timestamp};

use super::{DreamsService, map_store, parse_id};
use crate::types::{CandidateOutcome, DreamRun, DreamRunId, DreamRunTag, DreamStatus};

impl DreamsService {
    /// Fire one dream (scheduled through [`crate::fire::DreamFire`], or manual).
    /// Paused/archived scheduled fires are dropped (None).
    #[tracing::instrument(skip_all, name = "dreams.service::firing::fire", err(Debug, level = "debug"))]
    pub async fn fire(
        &self,
        ctx: &AuthContext,
        raw_id: &str,
        manual: bool,
    ) -> Result<Option<DreamRun>, ApiError> {
        let id = parse_id(raw_id)?;
        let dream = self.store.get(&ctx.workspace, &id).await.map_err(map_store)?;
        match dream.status {
            DreamStatus::Archived => {
                if manual {
                    return Err(ApiError::conflict_invalid_request("cannot run an archived dream"));
                }
                return Ok(None);
            }
            DreamStatus::Paused if !manual => return Ok(None),
            _ => {}
        }

        // 1. Propose.
        let candidates = self.proposer.propose(ctx, &dream).await?;
        let mut outcomes = Vec::with_capacity(candidates.len());
        let mut promoted = 0u32;
        let mut rejected = 0u32;

        for candidate in candidates {
            // Live content at the candidate's path (the gate's comparison target).
            let live = self.memories.content_at_path(ctx, &dream.memory_store_id, &candidate.path).await?;

            // 2. Review against live memory.
            let verdict =
                self.gate.review(ctx, &candidate, live.as_ref().and_then(|m| m.content.as_deref())).await?;

            // 3. Pass → write the version (create or update). Fail → nothing.
            let memory_version_id = if verdict.promoted() {
                promoted += 1;
                let head = match live {
                    Some(existing) => {
                        self.memories
                            .update_memory(
                                ctx,
                                &dream.memory_store_id,
                                existing.id.as_str(),
                                UpdateMemoryRequest {
                                    content: Some(candidate.content.clone()),
                                    ..Default::default()
                                },
                            )
                            .await?
                    }
                    None => {
                        self.memories
                            .create_memory(
                                ctx,
                                &dream.memory_store_id,
                                CreateMemoryRequest {
                                    path: Some(candidate.path.clone()),
                                    content: Some(candidate.content.clone()),
                                },
                            )
                            .await?
                    }
                };
                Some(head.memory_version_id.as_str().to_owned())
            } else {
                rejected += 1;
                None
            };

            outcomes.push(CandidateOutcome { candidate, verdict, memory_version_id });
        }

        let run = DreamRun {
            candidates: outcomes,
            created_at: Timestamp::now(),
            dream_id: dream.id.clone(),
            id: DreamRunId::generate(),
            promoted_count: promoted,
            rejected_count: rejected,
            tag: DreamRunTag::DreamRun,
        };
        self.store.push_run(&ctx.workspace, run.clone()).await.map_err(map_store)?;
        Ok(Some(run))
    }
}
