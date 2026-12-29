use std::collections::HashMap;

const USER_PROFILES: &str = include_str!("../../../.specs/user-profiles/test-scenarios.md");

/// One scenario: each column's value, by the column's name.
pub type Scenario = HashMap<&'static str, &'static str>;

/// The user profile scenarios of `model`.
pub fn user_profile_scenarios(model: &str) -> Vec<Scenario> {
    let prefix = format!("| {model}-");
    let mut columns = Vec::new();
    let mut scenarios = Vec::new();
    for line in USER_PROFILES.lines() {
        if line.starts_with("| ID |") {
            columns = cells(line).collect();
        }
        if line.starts_with(&prefix) {
            scenarios.push(columns.iter().copied().zip(cells(line)).collect());
        }
    }
    scenarios
}

fn cells(line: &'static str) -> impl Iterator<Item = &'static str> {
    line.trim_matches('|').split('|').map(str::trim)
}
