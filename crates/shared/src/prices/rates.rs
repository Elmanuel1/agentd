//! One list entry's rates, as LiteLLM states them: US dollars per token, as
//! JSON numbers, with `_above_<N>k_tokens` rates for long prompts.

use serde_json::{Map, Value};

const INPUT: &str = "input_cost_per_token";
const OUTPUT: &str = "output_cost_per_token";
const CACHE_WRITE: &str = "cache_creation_input_token_cost";
const CACHE_READ: &str = "cache_read_input_token_cost";

/// A model's list rates, in billionths of a US dollar per token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Price {
    /// Uncached input.
    pub input: u64,
    /// A 5-minute cache write.
    pub cache_write: u64,
    /// A cache hit or refresh.
    pub cache_read: u64,
    /// Output.
    pub output: u64,
}

impl Price {
    /// What the tokens cost, in billionths of a US dollar.
    #[must_use]
    pub fn nanos(&self, input: u64, cache_write: u64, cache_read: u64, output: u64) -> u64 {
        input * self.input
            + cache_write * self.cache_write
            + cache_read * self.cache_read
            + output * self.output
    }
}

/// The rates an entry states for one prompt size; `None` for one it lacks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Stated {
    input: Option<u64>,
    output: Option<u64>,
    cache_write: Option<u64>,
    cache_read: Option<u64>,
}

/// An entry's base rates, and those for a prompt over each number of tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Rates {
    input: u64,
    output: u64,
    base: Stated,
    over: Vec<(u64, Stated)>,
}

impl Rates {
    /// `entry`'s rates; `None` when it has no base input or output rate, or
    /// one of the rates it states is not a number.
    pub(super) fn read(entry: &Map<String, Value>) -> Option<Self> {
        let base = stated(entry, "")?;
        let mut thresholds: Vec<u64> = entry.keys().filter_map(|key| threshold(key)).collect();
        thresholds.sort_unstable();
        thresholds.dedup();
        let over = thresholds
            .into_iter()
            .map(|thousands| {
                let rates = stated(entry, &format!("_above_{thousands}k_tokens"))?;
                Some((thousands.checked_mul(1000)?, rates))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self { input: base.input?, output: base.output?, base, over })
    }

    /// The rates of a prompt of `prompt_tokens`, cache reads and writes included.
    pub(super) fn at(&self, prompt_tokens: u64) -> Price {
        let long = self.over.iter().rev().find(|(over, _)| prompt_tokens > *over);
        let tier = long.map(|(_, rates)| *rates).unwrap_or_default();
        let input = tier.input.unwrap_or(self.input);
        Price {
            input,
            cache_write: tier.cache_write.or(self.base.cache_write).unwrap_or(input),
            cache_read: tier.cache_read.or(self.base.cache_read).unwrap_or(input),
            output: tier.output.unwrap_or(self.output),
        }
    }
}

/// The threshold of a long-prompt rate, in thousands of tokens. A suffix
/// after it (`_batches`), or one before it (`_above_1hr`), names a rate
/// agentd never pays.
fn threshold(key: &str) -> Option<u64> {
    let (rate, over) = key.split_once("_above_")?;
    [INPUT, OUTPUT, CACHE_WRITE, CACHE_READ].contains(&rate).then_some(())?;
    over.strip_suffix("k_tokens")?.parse().ok()
}

fn stated(entry: &Map<String, Value>, suffix: &str) -> Option<Stated> {
    let rate = |name: &str| match entry.get(&format!("{name}{suffix}")) {
        None | Some(Value::Null) => Some(None),
        Some(value) => nanos(value).map(Some),
    };
    Some(Stated {
        input: rate(INPUT)?,
        output: rate(OUTPUT)?,
        cache_write: rate(CACHE_WRITE)?,
        cache_read: rate(CACHE_READ)?,
    })
}

/// A rate in dollars per token as billionths of a dollar, rounded half up.
/// Read from the number's decimal text: `3.125e-7` is not exact in binary.
fn nanos(rate: &Value) -> Option<u64> {
    let text = rate.as_number()?.to_string();
    let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits: u128 = format!("{whole}{fraction}").parse().ok()?;
    let shift = exponent.parse::<i32>().ok()? - i32::try_from(fraction.len()).ok()? + 9;
    let power = 10_u128.checked_pow(shift.unsigned_abs());
    let scaled = match shift >= 0 {
        true => digits.checked_mul(power?)?,
        false => power.map_or(0, |p| (digits + p / 2) / p),
    };
    u64::try_from(scaled).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rates(entry: Value) -> Option<Rates> {
        Rates::read(entry.as_object().unwrap())
    }

    #[test]
    fn e135_a_rate_is_read_exactly_and_rounds_half_up() {
        for (rate, want) in [
            (json!(1e-07), 100),
            (json!(3.125e-07), 313),
            (json!(8.75e-09), 9),
            (json!(1.5e-07), 150),
            (json!(0.0), 0),
            (json!(0), 0),
            (json!(2), 2_000_000_000),
            (json!(0.01), 10_000_000),
            (json!(1e-30), 0),
        ] {
            assert_eq!(nanos(&rate), Some(want), "{rate}");
        }
        assert_eq!(nanos(&json!(-1e-07)), None);
        assert_eq!(nanos(&json!("1e-07")), None);
    }

    #[test]
    fn e136_an_entry_with_a_rate_that_is_no_number_is_unpriced() {
        assert_eq!(rates(json!({"input_cost_per_token": "n/a", "output_cost_per_token": 1e-06})), None);
        assert_eq!(rates(json!({"output_cost_per_token": 7.5e-06})), None, "E118: no input rate");
    }

    #[test]
    fn e11_a_long_prompt_pays_the_long_prompt_rates_and_never_the_batch_ones() {
        let r = rates(json!({
            "input_cost_per_token": 1e-06, "output_cost_per_token": 2e-06,
            "input_cost_per_token_above_200k_tokens": 3e-06, "output_cost_per_token_above_200k_tokens": 4e-06,
            "input_cost_per_token_batches": 5e-07, "output_cost_per_token_batches": 1e-06,
            "input_cost_per_token_above_200k_tokens_batches": 1.5e-06,
        }))
        .unwrap();
        assert_eq!((r.at(250_000).input, r.at(250_000).output), (3_000, 4_000));
    }

    #[test]
    fn e12_a_missing_cache_rate_is_the_input_rate_of_its_tier() {
        let r = rates(json!({
            "input_cost_per_token": 1e-06, "output_cost_per_token": 2e-06,
            "input_cost_per_token_above_200k_tokens": 3e-06, "output_cost_per_token_above_200k_tokens": 4e-06,
        }))
        .unwrap();
        let base = Price { input: 1_000, cache_write: 1_000, cache_read: 1_000, output: 2_000 };
        let long = Price { input: 3_000, cache_write: 3_000, cache_read: 3_000, output: 4_000 };
        assert_eq!(r.at(200_000), base, "E42: exactly at the threshold");
        assert_eq!(r.at(200_001), long);
    }

    #[test]
    fn e77_the_highest_tier_passed_prices_the_call_and_a_rate_it_lacks_is_the_base_one() {
        let r = rates(json!({
            "input_cost_per_token": 1e-06, "output_cost_per_token": 2e-06, "cache_read_input_token_cost": 1e-07,
            "input_cost_per_token_above_128k_tokens": 5e-06, "input_cost_per_token_above_200k_tokens": 6e-06,
        }))
        .unwrap();
        assert_eq!(r.at(250_000), Price { input: 6_000, cache_write: 6_000, cache_read: 100, output: 2_000 });
        assert_eq!(r.at(150_000).input, 5_000);
    }

    #[test]
    fn e43_e137_hourly_and_batch_rates_are_never_read_as_a_tier() {
        let r = rates(json!({
            "input_cost_per_token": 1e-07, "output_cost_per_token": 5e-07,
            "cache_creation_input_token_cost": 1.25e-07,
            "cache_creation_input_token_cost_above_1hr": 2e-07,
            "cache_creation_input_token_cost_above_100k_tokens": 6.25e-07,
            "cache_creation_input_token_cost_above_1hr_above_100k_tokens": 1e-06,
            "cache_creation_input_token_cost_above_100k_tokens_batches": 3.125e-07,
        }))
        .unwrap();
        assert_eq!(r.at(150_000).cache_write, 625);
        assert_eq!(r.at(100_000).cache_write, 125);
        assert_eq!(r.over.len(), 1);
    }

    #[test]
    fn a_million_tokens_cost_the_listed_rate() {
        let haiku = Price { input: 1_000, cache_write: 1_250, cache_read: 100, output: 5_000 };
        let m = 1_000_000;
        assert_eq!(haiku.nanos(m, 0, 0, 0), 1_000_000_000);
        assert_eq!(haiku.nanos(0, m, 0, 0), 1_250_000_000);
        assert_eq!(haiku.nanos(0, 0, m, 0), 100_000_000);
        assert_eq!(haiku.nanos(0, 0, 0, m), 5_000_000_000);
    }
}
