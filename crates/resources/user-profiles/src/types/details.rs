use serde::{Deserialize, Serialize};
use shared::{ApiError, Patch, Timestamp};

use super::list::value;
use super::requests::validate_text;

/// How far in the future `onboarded_at` may be, for a caller whose clock runs ahead.
const CLOCK_SKEW: std::time::Duration = std::time::Duration::from_secs(60);

/// The entity's account on the application, by the application's own decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountStatus {
    /// Neither restricted nor barred.
    Active,
    /// Restricted, and may be restored.
    Suspended,
    /// Barred.
    Blocked,
}

/// What kind of entity the profile is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityType {
    /// A person.
    Individual,
    /// A company.
    Business,
    /// A non-profit organization.
    NonProfit,
    /// A government body.
    Government,
}

/// What the application says of the entity. Every field is on the wire,
/// `null` until it is set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalUserDetails {
    /// The entity's account on the application.
    pub account_status: Option<AccountStatus>,
    /// ISO 3166-1 alpha-2, upper case.
    pub country: Option<String>,
    /// A hash the application made of the email address.
    pub email_hash: Option<String>,
    /// What kind of entity it is.
    pub entity_type: Option<EntityType>,
    /// A hash the application made of the name.
    pub name_hash: Option<String>,
    /// When the entity opened its account with the application.
    pub onboarded_at: Option<Timestamp>,
    /// The application's own reference. Not unique.
    pub reference_id: Option<String>,
}

/// The details of a create or update body. A field left out keeps its value,
/// and one that is set cannot be cleared.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ExternalUserDetailsParams {
    account_status: Patch<String>,
    country: Patch<String>,
    email_hash: Patch<String>,
    entity_type: Patch<String>,
    name_hash: Patch<String>,
    onboarded_at: Patch<String>,
    reference_id: Patch<String>,
}

impl ExternalUserDetailsParams {
    /// `current` with the fields sent replaced.
    pub(super) fn apply(
        self,
        current: ExternalUserDetails,
        now: Timestamp,
    ) -> Result<ExternalUserDetails, ApiError> {
        let country = sent("country", self.country)?;
        if country.as_ref().is_some_and(|c| c.len() != 2 || !c.bytes().all(|b| b.is_ascii_uppercase())) {
            return Err(refused("country", "value must be two upper-case letters"));
        }
        let account_status = sent("account_status", self.account_status)?
            .map(|raw| value("external_user_details.account_status", &raw, "active, suspended, blocked"));
        let entity_type = sent("entity_type", self.entity_type)?.map(|raw| {
            value("external_user_details.entity_type", &raw, "individual, business, non_profit, government")
        });
        let onboarded_at = sent("onboarded_at", self.onboarded_at)?
            .map(|raw| serde_json::from_value::<Timestamp>(raw.into()))
            .transpose()
            .map_err(|_| refused("onboarded_at", "value must be an RFC 3339 time"))?;
        // A year below 0 is written with a sign, which does not read back.
        if onboarded_at.is_some_and(|at| at.to_wire().starts_with('-')) {
            return Err(refused("onboarded_at", "value must not be before the year 0"));
        }
        if onboarded_at.is_some_and(|at| at.earlier_by(CLOCK_SKEW) > now) {
            return Err(refused("onboarded_at", "value must be no more than 1 minute in the future"));
        }
        Ok(ExternalUserDetails {
            account_status: account_status.transpose()?.or(current.account_status),
            country: country.or(current.country),
            email_hash: text("email_hash", self.email_hash)?.or(current.email_hash),
            entity_type: entity_type.transpose()?.or(current.entity_type),
            name_hash: text("name_hash", self.name_hash)?.or(current.name_hash),
            onboarded_at: onboarded_at.or(current.onboarded_at),
            reference_id: text("reference_id", self.reference_id)?.or(current.reference_id),
        })
    }
}

fn refused(field: &str, why: &str) -> ApiError {
    ApiError::invalid_request(format!("external_user_details.{field}: {why}"))
}

/// The value sent for `field`, if any; `null` is refused.
fn sent<T>(field: &str, value: Patch<T>) -> Result<Option<T>, ApiError> {
    match value {
        Patch::Keep => Ok(None),
        Patch::Clear => Err(refused(field, "value must not be null")),
        Patch::Set(v) => Ok(Some(v)),
    }
}

fn text(field: &str, value: Patch<String>) -> Result<Option<String>, ApiError> {
    let value = sent(field, value)?;
    if let Some(v) = &value {
        validate_text(&format!("external_user_details.{field}"), v)?;
    }
    Ok(value)
}
