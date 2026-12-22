//! What a call costs at its model's list rates.

use sessions::events::ModelUsage;
use shared::prices::Lists;
use shared::route::ModelRoute;

/// The cost in US dollars of a call to `id` that used `u`; `None` when no
/// list prices it.
pub(super) fn of(route: &dyn ModelRoute, id: &str, u: &ModelUsage, lists: &Lists) -> Option<f64> {
    let prompt = u.input_tokens + u.cache_creation_input_tokens + u.cache_read_input_tokens;
    let price = route.price(id, prompt, lists)?;
    let nanos = price.nanos(
        u.input_tokens,
        u.cache_creation_input_tokens,
        u.cache_read_input_tokens,
        u.output_tokens,
    );
    Some(nanos as f64 / 1e9)
}
