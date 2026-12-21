//! Protocol shared by the web app and its SharedWorker.
//!
//! The worker is a separate WASM artifact. Keeping the envelope and version in
//! one crate prevents the two sides from drifting while still allowing the
//! worker to compile the application/data layer independently.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Version of the worker message contract. Bump whenever a request/response
/// payload or an endpoint name changes incompatibly.
pub const WORKER_PROTOCOL_VERSION: u32 = 17;

/// Name of the SQLite file inside the browser VFS.
pub const WEB_DATABASE_FILE: &str = "address-explorer.db";

/// Request sent from a tab to the SharedWorker.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkerRequest {
    /// Monotonic per-tab request id.
    pub id: u64,
    /// Endpoint name, for example `settings.get_theme`.
    pub endpoint: String,
    /// JSON payload with the endpoint arguments.
    #[serde(default)]
    pub payload: Value,
}

/// Response sent from the SharedWorker to one tab.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkerResponse {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl WorkerResponse {
    pub fn success(id: u64, result: Value) -> Self {
        Self {
            id,
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn failure(id: u64, error: impl Into<String>) -> Self {
        Self {
            id,
            ok: false,
            result: None,
            error: Some(error.into()),
        }
    }
}

/// One-time handshake sent before the first endpoint request.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkerHello {
    pub protocol_version: u32,
    pub app_version: String,
    /// URL of the PWA-cached packed pricing asset.
    pub seed_url: String,
    /// Clear the browser database before opening it (used by import/tests).
    #[serde(default)]
    pub reset: bool,
}

/// Worker readiness message.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkerReady {
    pub protocol_version: u32,
    pub app_version: String,
    pub database: String,
}

/// Broadcast after a write endpoint commits.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DataChanged {
    pub revision: u64,
}

/// Progress sent only to the tab that owns the running request.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkerProgress {
    /// Request id this update belongs to.
    pub id: u64,
    /// Completed logical work units.
    pub completed: u64,
    /// Expected total units, or `None` while the work is indeterminate.
    #[serde(default)]
    pub total: Option<u64>,
}

/// Message sent from the SharedWorker to a tab: either an interim progress
/// update or the final response for a request.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WorkerMessage {
    Progress(WorkerProgress),
    Response(WorkerResponse),
}

#[cfg(test)]
mod tests {
    use super::{WorkerMessage, WorkerProgress, WorkerResponse, WORKER_PROTOCOL_VERSION};

    #[test]
    fn worker_protocol_version_is_seventeen() {
        assert_eq!(WORKER_PROTOCOL_VERSION, 17);
    }

    #[test]
    fn progress_and_responses_parse_without_collision() {
        let progress = serde_json::to_string(&WorkerProgress {
            id: 7,
            completed: 3,
            total: Some(10),
        })
        .expect("progress json"); // allow-unwrap: test serialization.
        let parsed: WorkerMessage = serde_json::from_str(&progress).expect("progress message"); // allow-unwrap: test parse.
        assert!(matches!(
            parsed,
            WorkerMessage::Progress(WorkerProgress {
                id: 7,
                completed: 3,
                total: Some(10)
            })
        ));
        let response = serde_json::to_string(&WorkerResponse::success(
            7,
            serde_json::json!({ "ok": true }),
        ))
        .expect("response json"); // allow-unwrap: test serialization.
        let parsed: WorkerMessage = serde_json::from_str(&response).expect("response message"); // allow-unwrap: test parse.
        assert!(matches!(
            parsed,
            WorkerMessage::Response(WorkerResponse {
                id: 7,
                ok: true,
                ..
            })
        ));
    }
}
