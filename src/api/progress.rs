//! Remote request progress registry and polling payload.
//!
//! The client sends a random progress id as a query parameter on tracked
//! Remote calls. Controllers capture that id from the Dioxus request context
//! and report unit updates here; the UI polls the read-only endpoint.
#![allow(dead_code)]

use crate::domain::ProgressUpdate;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const STALE_AFTER: Duration = Duration::from_secs(30);
const MAX_AGE: Duration = Duration::from_secs(10 * 60);

struct Entry {
    update: ProgressUpdate,
    updated_at: Instant,
    created_at: Instant,
}

static REGISTRY: LazyLock<Mutex<HashMap<String, Entry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn valid_progress_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn with_registry<T>(action: impl FnOnce(&mut HashMap<String, Entry>) -> T) -> T {
    let mut registry = match REGISTRY.lock() {
        Ok(registry) => registry,
        Err(poisoned) => poisoned.into_inner(),
    };
    prune(&mut registry, Instant::now());
    action(&mut registry)
}

fn prune(registry: &mut HashMap<String, Entry>, now: Instant) {
    registry.retain(|_, entry| {
        now.saturating_duration_since(entry.updated_at) < STALE_AFTER
            && now.saturating_duration_since(entry.created_at) < MAX_AGE
    });
}

/// The validated progress id attached to the current server-function request.
pub(crate) fn current_progress_id() -> Option<String> {
    let context = dioxus::fullstack::FullstackContext::current()?;
    let parts = context.parts_mut();
    let query = parts.uri.query()?;
    let params: HashMap<String, String> = serde_urlencoded::from_str(query).ok()?;
    params
        .get("progress_id")
        .filter(|id| valid_progress_id(id))
        .cloned()
}

pub(crate) fn register(id: &str) {
    if !valid_progress_id(id) {
        return;
    }
    let now = Instant::now();
    with_registry(|registry| {
        registry.insert(
            id.to_string(),
            Entry {
                update: ProgressUpdate::indeterminate(),
                updated_at: now,
                created_at: now,
            },
        );
    });
}

pub(crate) fn update(id: &str, update: ProgressUpdate) {
    if !valid_progress_id(id) {
        return;
    }
    let now = Instant::now();
    with_registry(|registry| {
        if let Some(entry) = registry.get_mut(id) {
            entry.update = update;
            entry.updated_at = now;
        } else {
            registry.insert(
                id.to_string(),
                Entry {
                    update,
                    updated_at: now,
                    created_at: now,
                },
            );
        }
    });
}

pub(crate) fn finish(id: &str) {
    if !valid_progress_id(id) {
        return;
    }
    with_registry(|registry| {
        registry.remove(id);
    });
}

pub(crate) fn lookup(id: &str) -> Option<ProgressUpdate> {
    if !valid_progress_id(id) {
        return None;
    }
    with_registry(|registry| registry.get(id).map(|entry| entry.update))
}

#[cfg(all(feature = "server", not(any(feature = "desktop", feature = "mobile"))))]
pub(crate) async fn get_progress(
    dioxus::server::axum::extract::Path(id): dioxus::server::axum::extract::Path<String>,
) -> dioxus::server::axum::response::Response {
    use dioxus::server::axum::{http::StatusCode, response::IntoResponse, Json};

    if let Some(update) = lookup(&id) {
        return Json(update).into_response();
    }
    (
        StatusCode::NOT_FOUND,
        Json(serde_json::json!({
            "message": "unknown or expired progress id",
            "code": StatusCode::NOT_FOUND.as_u16(),
            "data": null,
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ids_and_manages_entries() {
        assert!(valid_progress_id(&"a".repeat(32)));
        assert!(!valid_progress_id(&"A".repeat(32)));
        assert!(!valid_progress_id("short"));
        let id = "b".repeat(32);
        register(&id);
        assert_eq!(lookup(&id), Some(ProgressUpdate::indeterminate()));
        update(&id, ProgressUpdate::determinate(2, 5));
        assert_eq!(lookup(&id), Some(ProgressUpdate::determinate(2, 5)));
        finish(&id);
        assert_eq!(lookup(&id), None);
        register("not-valid");
        assert_eq!(lookup("not-valid"), None);
    }
}
