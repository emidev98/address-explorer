//! Import request-body limits.
//!
//! Import bodies are buffered so chunked requests cannot bypass the
//! backup-derived cap. Ordinary requests use the router's `DefaultBodyLimit`.

use crate::domain::security_settings::SecuritySettings;
use crate::security::policy;
use dioxus::server::axum::{
    body::{to_bytes, Body},
    extract::Request,
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};

/// Hard ceiling accepted by the axum extractor. Import bodies are capped at the
/// smaller of this and the policy-derived backup cap.
pub const MAX_BACKUP_REQUEST_BYTES: usize = 720 * 1024 * 1024;

pub async fn layer(request: Request, next: Next) -> Response {
    let is_import = request.uri().path().ends_with("/api/data/import")
        || request.uri().path().ends_with("/api/data/import-encrypted");
    if !is_import {
        return next.run(request).await;
    }
    let limit = import_limit(&policy::current());

    if let Some(length) = request
        .headers()
        .get(dioxus::server::axum::http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
    {
        if length > limit as u64 {
            return too_large(limit);
        }
    }

    let (parts, body) = request.into_parts();
    let bytes = match to_bytes(body, limit).await {
        Ok(bytes) => bytes,
        Err(_) => return too_large(limit),
    };
    let request = Request::from_parts(parts, Body::from(bytes));
    next.run(request).await
}

fn import_limit(settings: &SecuritySettings) -> usize {
    (settings.max_backup_request_bytes() as usize).min(MAX_BACKUP_REQUEST_BYTES)
}

fn too_large(limit: usize) -> Response {
    let body = Json(serde_json::json!({
        "message": format!("request body exceeds the {limit}-byte limit"),
        "code": StatusCode::PAYLOAD_TOO_LARGE.as_u16(),
        "data": null,
    }));
    (StatusCode::PAYLOAD_TOO_LARGE, body).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_limit_derives_from_the_backup_cap_and_is_capped() {
        let mut settings = SecuritySettings::default();
        assert_eq!(
            import_limit(&settings),
            settings.max_backup_request_bytes() as usize
        );
        assert!(import_limit(&settings) < MAX_BACKUP_REQUEST_BYTES);

        settings.max_backup_bytes = 600 * 1024 * 1024;
        assert_eq!(import_limit(&settings), MAX_BACKUP_REQUEST_BYTES);
    }
}
