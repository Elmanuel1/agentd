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

impl ExternalUserDetails {
    /// These details with the ones `sent` replaced.
    pub(super) fn replaced(self, sent: Self) -> Self {
        Self {
            account_status: sent.account_status.or(self.account_status),
            country: sent.country.or(self.country),
            email_hash: sent.email_hash.or(self.email_hash),
            entity_type: sent.entity_type.or(self.entity_type),
            name_hash: sent.name_hash.or(self.name_hash),
            onboarded_at: sent.onboarded_at.or(self.onboarded_at),
            reference_id: sent.reference_id.or(self.reference_id),
        }
    }
}

/// The details of a create or update body. A create reads `null` as left out;
/// an update refuses it, because a detail that is set cannot be cleared.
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
    /// Refuse a field sent as `null`.
    pub(super) fn refuse_null(&self) -> Result<(), ApiError> {
        let fields = [
            ("account_status", &self.account_status),
            ("country", &self.country),
            ("email_hash", &self.email_hash),
            ("entity_type", &self.entity_type),
            ("name_hash", &self.name_hash),
            ("onboarded_at", &self.onboarded_at),
            ("reference_id", &self.reference_id),
        ];
        match fields.iter().find(|(_, value)| matches!(value, Patch::Clear)) {
            Some((field, _)) => Err(refused(field, "value must not be null")),
            None => Ok(()),
        }
    }

    /// The details sent, each within its limits; `None` for the rest.
    pub(super) fn checked(self, now: Timestamp) -> Result<ExternalUserDetails, ApiError> {
        let country = self.country.apply_to_option(None);
        if country.as_ref().is_some_and(|c| c.len() != 2 || !c.bytes().all(|b| b.is_ascii_uppercase())) {
            return Err(refused("country", "value must be two upper-case letters"));
        }
        let account_status = self
            .account_status
            .apply_to_option(None)
            .map(|raw| value("external_user_details.account_status", &raw, "active, suspended, blocked"));
        let entity_type = self.entity_type.apply_to_option(None).map(|raw| {
            value("external_user_details.entity_type", &raw, "individual, business, non_profit, government")
        });
        let onboarded_at = self
            .onboarded_at
            .apply_to_option(None)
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
            account_status: account_status.transpose()?,
            country,
            email_hash: text("email_hash", self.email_hash)?,
            entity_type: entity_type.transpose()?,
            name_hash: text("name_hash", self.name_hash)?,
            onboarded_at,
            reference_id: text("reference_id", self.reference_id)?,
        })
    }
}

fn refused(field: &str, why: &str) -> ApiError {
    ApiError::invalid_request(format!("external_user_details.{field}: {why}"))
}

fn text(field: &str, value: Patch<String>) -> Result<Option<String>, ApiError> {
    let value = value.apply_to_option(None);
    if let Some(v) = &value {
        validate_text(&format!("external_user_details.{field}"), v)?;
    }
    Ok(value)
}
