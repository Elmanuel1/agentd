//! What a thread's next model call is: its turn, or a compaction first.

use super::Tier;
use super::checkpoint::View;
use super::summary;

/// The thread's next step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Its turn's call.
    Turn,
    /// A compaction of the prompt's events before `cut`.
    Compact {
        /// Where it cuts.
        cut: usize,
        /// Why (`estimate`, `context_full`).
        reason: &'static str,
    },
    /// Neither: the conversation fills the window and no compaction helps.
    Overflowed(&'static str),
}

/// What follows `view`, whose prompt needs `tier`, on `model`. No call
/// follows a compaction with another one, unless the model changed since it
/// (CP-10): the turn runs, and a window it fills again ends it.
pub fn next(view: &View<'_>, tier: Tier, model: &str) -> Next {
    if view.refilled {
        return Next::Overflowed("the context window is still exceeded after a compaction");
    }
    let cut = summary::cut(&view.prompt);
    if view.context_full {
        let nothing = Next::Overflowed("the context window is exceeded with nothing left to compact");
        return cut.map_or(nothing, |cut| Next::Compact { cut, reason: "context_full" });
    }
    let redo = view.checkpoint.as_ref().is_some_and(|cp| cp.model != model);
    let over = tier == Tier::Compact && !view.compacted;
    match cut.filter(|_| !view.attempted && (over || redo)) {
        Some(cut) => Next::Compact { cut, reason: "estimate" },
        None => Next::Turn,
    }
}

#[cfg(test)]
pub(super) mod tests;
