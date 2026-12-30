use crate::error::ApiError;

/// The direction of a list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Order {
    /// Oldest or lowest first.
    Asc,
    /// Newest or highest first.
    #[default]
    Desc,
}

impl Order {
    /// `asc` or `desc`; `default` when left out.
    pub fn parse(raw: Option<&str>, default: Self) -> Result<Self, ApiError> {
        match raw {
            None => Ok(default),
            Some("asc") => Ok(Self::Asc),
            Some("desc") => Ok(Self::Desc),
            Some(_) => Err(ApiError::invalid_request("order: Input should be 'asc' or 'desc'")),
        }
    }
}
