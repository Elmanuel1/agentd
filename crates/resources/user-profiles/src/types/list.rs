use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use shared::{ApiError, ListQuery, ListSpec, Pagination};

const LIST: ListSpec =
    ListSpec::managed(&["enforcement_status", "enforcement_status[]", "order", "order_by"]);

/// What a list sorts by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderBy {
    /// When each profile was created.
    #[default]
    CreatedAt,
    /// Its name, whatever the case of its ASCII letters; one with no name comes last.
    Name,
}

/// The direction of a list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    /// Oldest or lowest first.
    Asc,
    /// Newest or highest first.
    #[default]
    Desc,
}

/// A provider's block on the profile. agentd learns of none, so every profile is `unrestricted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnforcementStatus {
    /// No open action.
    Unrestricted,
    /// An identity check is under review.
    Pending,
    /// An open restriction.
    Restricted,
    /// An open ban.
    Banned,
}

/// `GET /v1/user_profiles` query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserProfileList {
    /// The page.
    pub page: Pagination,
    /// What it sorts by.
    pub order_by: OrderBy,
    /// In which direction.
    pub order: Order,
    /// The status filter leaves every profile out.
    pub none: bool,
}

impl UserProfileList {
    /// Check and read the query.
    pub fn parse(query: &ListQuery) -> Result<Self, ApiError> {
        let params = query.map();
        let statuses: Vec<EnforcementStatus> = query
            .all("enforcement_status")
            .into_iter()
            .map(|raw| value("enforcement_status", raw, "unrestricted, pending, restricted, banned"))
            .collect::<Result<_, _>>()?;
        let order_by = params.get("order_by").map(|raw| value("order_by", raw, "created_at, name"));
        let order = params.get("order").map(|raw| value("order", raw, "asc, desc"));
        Ok(Self {
            page: LIST.parse(&params)?,
            order_by: order_by.transpose()?.unwrap_or_default(),
            order: order.transpose()?.unwrap_or_default(),
            none: !statuses.is_empty() && !statuses.contains(&EnforcementStatus::Unrestricted),
        })
    }
}

fn value<T: DeserializeOwned>(param: &str, raw: &str, allowed: &str) -> Result<T, ApiError> {
    serde_json::from_value(raw.into())
        .map_err(|_| ApiError::invalid_request(format!("{param} must be one of: {allowed}")))
}
