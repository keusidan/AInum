//! The error answer of every endpoint: an OpenAI-style JSON body with an `ainum_error` type and a stable code.

use arce_base::collab::meter::UseError;
use arce_base::collab::protocol::error_json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: String,
    pub message: String,
    pub retry_after_secs: Option<u64>,
}

impl ApiError {
    pub fn new(status: u16, code: &str, message: &str) -> Self {
        Self {
            status: StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            code: code.to_string(),
            message: message.to_string(),
            retry_after_secs: None,
        }
    }

    pub fn bad_request(code: &str, message: &str) -> Self {
        Self::new(400, code, message)
    }

    pub fn unauthorized(code: &str, message: &str) -> Self {
        Self::new(401, code, message)
    }

    pub fn not_found(code: &str, message: &str) -> Self {
        Self::new(404, code, message)
    }

    pub fn too_many() -> Self {
        Self::new(429, "ip_rate_limited", "too many requests from this address")
    }
}

impl From<UseError> for ApiError {
    fn from(e: UseError) -> Self {
        let mut a = ApiError::new(e.http_status(), e.code(), e.message());
        a.retry_after_secs = e.retry_after_secs();
        a
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut resp = (self.status, axum::Json(error_json(&self.code, &self.message))).into_response();
        if let Some(s) = self.retry_after_secs
            && let Ok(v) = HeaderValue::from_str(&s.to_string())
        {
            resp.headers_mut().insert(header::RETRY_AFTER, v);
        }
        resp
    }
}
