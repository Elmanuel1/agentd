//! The models this deployment accepts, and the live error for one it does
//! not.

use crate::ApiError;
use crate::prices::{Lists, lists};
use crate::route::route;

/// `` `model.id`: model "gpt-4": model is not supported ``
pub fn validate_model_supported<'a>(model_id: &'a str, catalog: &ModelCatalog) -> Result<&'a str, ApiError> {
    if catalog.supports(model_id) {
        Ok(model_id)
    } else {
        Err(ApiError::invalid_request(format!("`model.id`: model \"{model_id}\": model is not supported")))
    }
}

/// The model ids an agent may name: those the providers' lists have. It holds
/// no list of its own and reads no provider key.
#[derive(Debug, Clone, Default)]
pub struct ModelCatalog {
    fixed: Option<Lists>,
}

impl ModelCatalog {
    /// Answer from `lists` instead of the lists this process last read.
    #[must_use]
    pub fn of(lists: Lists) -> Self {
        Self { fixed: Some(lists) }
    }

    /// Whether a model id is accepted.
    #[must_use]
    pub fn supports(&self, id: &str) -> bool {
        let lists = self.fixed.clone().unwrap_or_else(lists);
        route(id).is_some_and(|r| r.accepts(id, &lists))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_catalog_exact_live_string() {
        let cat = ModelCatalog::of(Lists::default());
        let e = validate_model_supported("gpt-4", &cat).unwrap_err();
        assert_eq!(e.message, "`model.id`: model \"gpt-4\": model is not supported");
        assert!(validate_model_supported("claude-sonnet-4-6", &cat).is_ok());
        assert!(validate_model_supported("claude-sonnet-5-5", &cat).is_ok());
    }
}
