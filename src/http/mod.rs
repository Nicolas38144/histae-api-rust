mod body;
pub(crate) mod callbacks;
pub mod error;
pub mod extract;
pub mod health;
mod json;
pub mod lifecycle;
pub mod rate_limit;
pub mod router;

pub use error::ApiError;
pub use router::{HttpBuildError, HttpState, build_router, health_routes};

/// Read a non-list field only when exactly one textual value is present.
/// Callers map ambiguous input to their existing missing/invalid field error.
pub(crate) fn single_header(
    headers: &axum::http::HeaderMap,
    name: impl axum::http::header::AsHeaderName,
) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    value.to_str().ok()
}
