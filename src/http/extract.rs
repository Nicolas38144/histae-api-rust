use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, FromRequestParts, Json, Path, Query, Request};
use axum::http::StatusCode;
use axum::http::request::Parts;
use serde::de::DeserializeOwned;

use super::error::ApiError;

pub trait ApiDto {
    const ERROR_CODE: &'static str = "invalid_request_body";
    const ERROR_MESSAGE: &'static str = "The request body is invalid.";

    fn is_valid(&self) -> bool {
        true
    }
}

#[derive(Debug)]
pub struct ValidatedJson<T>(pub T);

#[derive(Debug)]
pub struct ValidatedQuery<T>(pub T);

#[derive(Debug)]
pub struct ValidatedPath<T>(pub T);

impl<S, T> FromRequest<S> for ValidatedJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned + ApiDto + Send,
{
    type Rejection = ApiError;

    async fn from_request(mut request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let value: T = match request.extensions_mut().remove::<super::json::ParsedJson>() {
            Some(parsed) => {
                drop(request);
                serde_json::from_value(parsed.0).map_err(|_| dto_error::<T>())?
            }
            // Standalone routers and requests with a different media type retain
            // Axum's content-type checks and rejection mapping.
            None => {
                Json::<T>::from_request(request, state)
                    .await
                    .map_err(json_error::<T>)?
                    .0
            }
        };
        if !value.is_valid() {
            return Err(dto_error::<T>());
        }
        Ok(Self(value))
    }
}

impl<S, T> FromRequestParts<S> for ValidatedQuery<T>
where
    S: Send + Sync,
    T: DeserializeOwned + ApiDto + Send,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        Query::<T>::from_request_parts(parts, state)
            .await
            .map_err(|_| dto_error::<T>())
            .and_then(|Query(value)| {
                if value.is_valid() {
                    Ok(Self(value))
                } else {
                    Err(dto_error::<T>())
                }
            })
    }
}

impl<S, T> FromRequestParts<S> for ValidatedPath<T>
where
    S: Send + Sync,
    T: DeserializeOwned + ApiDto + Send,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        Path::<T>::from_request_parts(parts, state)
            .await
            .map_err(|_| dto_error::<T>())
            .and_then(|Path(value)| {
                if value.is_valid() {
                    Ok(Self(value))
                } else {
                    Err(dto_error::<T>())
                }
            })
    }
}

fn json_error<T: ApiDto>(rejection: JsonRejection) -> ApiError {
    match rejection {
        JsonRejection::JsonDataError(_) | JsonRejection::MissingJsonContentType(_) => {
            dto_error::<T>()
        }
        other => ApiError::invalid_body_with_status(other.status()),
    }
}

fn dto_error<T: ApiDto>() -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, T::ERROR_CODE, T::ERROR_MESSAGE)
}

/// Keep the signed bytes paired with the exact document parsed by body admission.
/// Never reconstruct a signature input by serializing the value.
pub(crate) struct SignedJson {
    bytes: axum::body::Bytes,
    parsed: Option<super::json::ParsedJson>,
}

impl SignedJson {
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(crate) fn into_value(self) -> serde_json::Result<serde_json::Value> {
        match self.parsed {
            Some(parsed) => Ok(parsed.0),
            None => super::json::ParsedJson::parse(&self.bytes).map(|parsed| parsed.0),
        }
    }
}

impl<S: Send + Sync> FromRequest<S> for SignedJson {
    type Rejection = ApiError;

    async fn from_request(mut request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let parsed = request.extensions_mut().remove::<super::json::ParsedJson>();
        let bytes = axum::body::Bytes::from_request(request, state)
            .await
            .map_err(|error| ApiError::invalid_body_with_status(error.status()))?;
        Ok(Self { bytes, parsed })
    }
}
