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

        let backups = [600, 700];
        for megabytes in backups {
            settings.max_backup_bytes = megabytes * 1024 * 1024;
            assert_eq!(import_limit(&settings), MAX_BACKUP_REQUEST_BYTES);
        }
    }

    use dioxus::server::axum::{
        body::Body,
        http::{header::CONTENT_LENGTH, Request, StatusCode},
        middleware,
        routing::post,
        Router,
    };
    use tower::ServiceExt;

    async fn response_status(uri: &str, content_length: usize) -> StatusCode {
        let app = Router::new()
            .route("/api/data/import", post(|| async { StatusCode::OK }))
            .route("/api/settings/security", post(|| async { StatusCode::OK }))
            .layer(middleware::from_fn(super::layer));
        let request = Request::post(uri)
            .header(CONTENT_LENGTH, content_length)
            .body(Body::from(vec![0u8; 16]))
            .expect("request"); // allow-unwrap: test setup.
        app.oneshot(request).await.expect("response").status() // allow-unwrap: test setup.
    }

    #[tokio::test]
    async fn import_paths_use_the_backup_cap() {
        let oversized = 700 * 1024 * 1024;
        assert_eq!(
            response_status("/api/data/import", oversized).await,
            StatusCode::PAYLOAD_TOO_LARGE
        );
        assert_eq!(
            response_status("/api/data/import-encrypted", oversized).await,
            StatusCode::PAYLOAD_TOO_LARGE
        );
        assert_eq!(
            response_status("/api/data/import", 1024).await,
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn ordinary_paths_bypass_the_middleware() {
        assert_eq!(
            response_status("/api/settings/security", 700 * 1024 * 1024).await,
            StatusCode::OK
        );
    }
}
