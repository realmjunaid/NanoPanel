use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;

/// API error shown to the user: a plain message and a suggested fix.
/// Internal details go to the log, never to the response.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub hint: Option<String>,
}

#[derive(Serialize)]
struct Body<'a> {
    error: &'a str,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<&'a str>,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> ApiError {
        ApiError { status, code, message: message.into(), hint: None }
    }
    pub fn hint(mut self, h: impl Into<String>) -> ApiError {
        self.hint = Some(h.into());
        self
    }
    pub fn bad_request(msg: impl Into<String>) -> ApiError { ApiError::new(StatusCode::BAD_REQUEST, "bad_request", msg) }
    pub fn unauthorized() -> ApiError {
        ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", "You are not signed in.").hint("Sign in again.")
    }
    pub fn forbidden(msg: impl Into<String>) -> ApiError { ApiError::new(StatusCode::FORBIDDEN, "forbidden", msg) }
    pub fn not_found() -> ApiError { ApiError::new(StatusCode::NOT_FOUND, "not_found", "Not found.") }
    pub fn too_many() -> ApiError {
        ApiError::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", "Too many attempts.")
            .hint("Wait 15 minutes and try again.")
    }
    pub fn internal(e: impl std::fmt::Display) -> ApiError {
        tracing::error!("internal error: {e}");
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Something went wrong on the server.")
            .hint("Check the panel log for details.")
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> ApiError { ApiError::internal(e) }
}
impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> ApiError { ApiError::internal(e) }
}
impl From<nanopanel_core::validate::ValidationError> for ApiError {
    fn from(e: nanopanel_core::validate::ValidationError) -> ApiError { ApiError::bad_request(e.to_string()) }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Body { error: self.code, message: &self.message, hint: self.hint.as_deref() };
        (self.status, Json(body)).into_response()
    }
}

pub type ApiResult<T> = Result<T, ApiError>;
