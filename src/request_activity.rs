//! Tracks in-flight backend requests and real work progress for the global
//! loading indicator.
#[cfg(not(target_arch = "wasm32"))]
use crate::application::ProgressReporter;
use crate::domain::ProgressUpdate;
use std::collections::HashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::OnceLock;
use std::sync::{LazyLock, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;

pub(crate) const COMPLETION_FADE_MS: u64 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RequestPhase {
    Idle,
    Active,
    Completing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProgressMode {
    Indeterminate,
    Determinate,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RequestSnapshot {
    pub phase: RequestPhase,
    pub mode: ProgressMode,
    pub progress: f32,
    pub active_count: usize,
    pub completed: Option<u64>,
    pub total: Option<u64>,
}

#[derive(Debug, Clone)]
struct ActiveRequest {
    mode: ProgressMode,
    completed: u64,
    total: Option<u64>,
    display_fraction: f32,
}

impl ActiveRequest {
    fn new() -> Self {
        Self {
            mode: ProgressMode::Indeterminate,
            completed: 0,
            total: None,
            display_fraction: 0.0,
        }
    }

    fn apply(&mut self, update: ProgressUpdate) {
        let Some(total) = update.total.filter(|total| *total > 0) else {
            self.mode = ProgressMode::Indeterminate;
            self.completed = 0;
            self.total = None;
            return;
        };
        let completed = update.completed.min(total);
        let fraction = completed as f32 / total as f32;
        self.mode = ProgressMode::Determinate;
        self.completed = completed;
        self.total = Some(total);
        self.display_fraction = self.display_fraction.max(fraction).clamp(0.0, 1.0);
    }
}

#[derive(Debug, Default)]
struct ActivityState {
    active: HashMap<u64, ActiveRequest>,
    next_id: u64,
    session_peak: f32,
    completing_until_ms: Option<u64>,
}

impl ActivityState {
    fn start(&mut self) -> u64 {
        if self.active.is_empty() {
            self.completing_until_ms = None;
            self.session_peak = 0.0;
        }
        self.next_id = self.next_id.wrapping_add(1);
        let id = self.next_id;
        self.active.insert(id, ActiveRequest::new());
        id
    }

    fn update(&mut self, id: u64, update: ProgressUpdate) {
        if let Some(request) = self.active.get_mut(&id) {
            request.apply(update);
        }
    }

    fn finish(&mut self, id: u64, now_ms: u64) {
        if self.active.remove(&id).is_none() {
            return;
        }
        if self.active.is_empty() {
            self.session_peak = 1.0;
            self.completing_until_ms = Some(now_ms.saturating_add(COMPLETION_FADE_MS));
        }
    }

    fn snapshot(&mut self, now_ms: u64) -> RequestSnapshot {
        if let Some(until_ms) = self.completing_until_ms {
            if now_ms < until_ms {
                return RequestSnapshot {
                    phase: RequestPhase::Completing,
                    mode: ProgressMode::Determinate,
                    progress: 1.0,
                    active_count: 0,
                    completed: None,
                    total: None,
                };
            }
            self.completing_until_ms = None;
            self.session_peak = 0.0;
        }
        if self.active.is_empty() {
            return RequestSnapshot {
                phase: RequestPhase::Idle,
                mode: ProgressMode::Indeterminate,
                progress: 0.0,
                active_count: 0,
                completed: None,
                total: None,
            };
        }
        let active_count = self.active.len();
        if self
            .active
            .values()
            .any(|request| request.mode == ProgressMode::Indeterminate)
        {
            return RequestSnapshot {
                phase: RequestPhase::Active,
                mode: ProgressMode::Indeterminate,
                progress: 0.0,
                active_count,
                completed: None,
                total: None,
            };
        }
        let aggregate = self
            .active
            .values()
            .map(|request| request.display_fraction)
            .sum::<f32>()
            / active_count as f32;
        // A new request joining the burst can lower the equal-share average.
        // Hold the session high-water mark so the bar pauses instead of
        // moving backwards, then resumes once the aggregate catches up.
        self.session_peak = self.session_peak.max(aggregate).clamp(0.0, 1.0);
        let (completed, total) = if active_count == 1 {
            self.active
                .values()
                .next()
                .map(|request| (Some(request.completed), request.total))
                .unwrap_or((None, None))
        } else {
            (None, None)
        };
        RequestSnapshot {
            phase: RequestPhase::Active,
            mode: ProgressMode::Determinate,
            progress: self.session_peak,
            active_count,
            completed,
            total,
        }
    }
}

fn normalized_path(path: &str) -> String {
    let without_fragment = path.split('#').next().unwrap_or(path);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let mut normalized = String::with_capacity(without_query.len());
    for (index, segment) in without_query.split('/').enumerate() {
        if index > 0 {
            normalized.push('/');
        }
        if !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit()) {
            normalized.push_str(":id");
        } else if segment.len() >= 24 {
            normalized.push_str(":value");
        } else {
            normalized.push_str(segment);
        }
    }
    normalized
}

// Compiled on every target so tests cover classifications; callers are
// feature- and target-gated.
#[allow(dead_code)]
fn should_track_remote(_method: &str, path: &str) -> bool {
    !matches!(
        normalized_path(path).as_str(),
        "/api/health" | "/api/encryption/status" | "/api/encryption/touch" | "/api/session/status"
    )
}

#[allow(dead_code)]
fn should_track_worker(endpoint: &str) -> bool {
    !matches!(
        endpoint,
        "encryption.status" | "encryption.touch" | "session.status"
    )
}

#[cfg(not(target_arch = "wasm32"))]
static CLOCK_START: OnceLock<Instant> = OnceLock::new();

fn now_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        let now = js_sys::Date::now();
        if now.is_finite() && now > 0.0 {
            now as u64
        } else {
            0
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let start = CLOCK_START.get_or_init(Instant::now);
        u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

static TRACKER: LazyLock<Mutex<ActivityState>> =
    LazyLock::new(|| Mutex::new(ActivityState::default()));

fn with_state<T>(f: impl FnOnce(&mut ActivityState) -> T) -> T {
    let mut state = match TRACKER.lock() {
        Ok(guard) => guard,
        // One panicking caller must not disable progress tracking for the
        // rest of the session.
        Err(poisoned) => poisoned.into_inner(),
    };
    f(&mut state)
}

#[derive(Debug)]
pub(crate) struct RequestActivityGuard {
    id: u64,
    #[cfg(feature = "server")]
    progress_id: Option<String>,
}

impl RequestActivityGuard {
    fn new(id: u64) -> Self {
        Self {
            id,
            #[cfg(feature = "server")]
            progress_id: None,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn id(&self) -> u64 {
        self.id
    }
}

impl Drop for RequestActivityGuard {
    fn drop(&mut self) {
        let now = now_ms();
        with_state(|state| state.finish(self.id, now));
        #[cfg(feature = "server")]
        if let Some(progress_id) = &self.progress_id {
            crate::api::progress::finish(progress_id);
        }
    }
}

#[allow(dead_code)]
pub(crate) fn update_request(id: u64, update: ProgressUpdate) {
    with_state(|state| state.update(id, update));
}

pub(crate) fn snapshot() -> RequestSnapshot {
    let now = now_ms();
    with_state(|state| state.snapshot(now))
}

#[cfg(all(target_arch = "wasm32", feature = "web-client"))]
pub(crate) fn begin_worker(endpoint: &str) -> Option<RequestActivityGuard> {
    if !should_track_worker(endpoint) {
        return None;
    }
    let id = with_state(|state| state.start());
    Some(RequestActivityGuard::new(id))
}

#[cfg(any(
    all(feature = "remote-backend", not(target_arch = "wasm32")),
    all(feature = "web-client", target_arch = "wasm32")
))]
pub(crate) fn begin_remote(method: &str, path: &str) -> Option<RequestActivityGuard> {
    if !should_track_remote(method, path) {
        return None;
    }
    let id = with_state(|state| state.start());
    Some(RequestActivityGuard::new(id))
}

#[cfg(all(feature = "server", not(target_arch = "wasm32")))]
pub(crate) fn begin_local(method: &str, path: &str) -> Option<RequestActivityGuard> {
    if !should_track_remote(method, path) {
        return None;
    }
    let id = with_state(|state| state.start());
    let mut guard = RequestActivityGuard::new(id);
    if let Some(progress_id) = crate::api::progress::current_progress_id() {
        crate::api::progress::register(&progress_id);
        guard.progress_id = Some(progress_id);
    }
    Some(guard)
}

#[cfg(all(feature = "server", not(target_arch = "wasm32")))]
#[allow(dead_code)]
pub(crate) fn guard_reporter(guard: &Option<RequestActivityGuard>) -> ProgressReporter {
    let Some(request_guard) = guard.as_ref() else {
        return ProgressReporter::none();
    };
    let id = request_guard.id;
    let progress_id = request_guard.progress_id.clone();
    ProgressReporter::new(move |update| {
        update_request(id, update);
        if let Some(progress_id) = &progress_id {
            crate::api::progress::update(progress_id, update);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_paths_and_classifies_background_calls() {
        assert_eq!(
            normalized_path("/api/exchanges/42/reconcile?x=1#frag"),
            "/api/exchanges/:id/reconcile"
        );
        assert_eq!(normalized_path("/api/health?verbose=1"), "/api/health");
        assert_eq!(
            normalized_path(&format!("/api/items/{}", "a".repeat(24))),
            "/api/items/:value"
        );
        for path in [
            "/api/health",
            "/api/encryption/status",
            "/api/encryption/touch",
            "/api/session/status",
        ] {
            assert!(!should_track_remote("GET", path), "{path}");
        }
        assert!(should_track_remote("GET", "/api/addresses"));
        for endpoint in ["encryption.status", "encryption.touch", "session.status"] {
            assert!(!should_track_worker(endpoint), "{endpoint}");
        }
        assert!(should_track_worker("addresses.list"));
    }

    #[test]
    fn indeterminate_becomes_determinate_with_monotonic_fraction() {
        let mut state = ActivityState::default();
        assert_eq!(state.snapshot(0).phase, RequestPhase::Idle);
        let id = state.start();
        let started = state.snapshot(0);
        assert_eq!(started.phase, RequestPhase::Active);
        assert_eq!(started.mode, ProgressMode::Indeterminate);
        state.update(id, ProgressUpdate::determinate(0, 4));
        let zero = state.snapshot(0);
        assert_eq!(zero.mode, ProgressMode::Determinate);
        assert_eq!((zero.completed, zero.total), (Some(0), Some(4)));
        state.update(id, ProgressUpdate::determinate(2, 4));
        let half = state.snapshot(0);
        assert!((half.progress - 0.5).abs() < 1e-6);
        assert_eq!((half.completed, half.total), (Some(2), Some(4)));
        state.update(id, ProgressUpdate::determinate(2, 8));
        let rescaled = state.snapshot(0);
        assert!((rescaled.progress - 0.5).abs() < 1e-6);
        assert_eq!((rescaled.completed, rescaled.total), (Some(2), Some(8)));
        state.update(id, ProgressUpdate::determinate(8, 8));
        assert_eq!(state.snapshot(0).progress, 1.0);
        state.update(id, ProgressUpdate::indeterminate());
        assert_eq!(state.snapshot(0).mode, ProgressMode::Indeterminate);
        state.finish(id, 10);
        let fading = state.snapshot(129);
        assert_eq!(fading.phase, RequestPhase::Completing);
        assert_eq!(fading.progress, 1.0);
        assert_eq!(state.snapshot(130).phase, RequestPhase::Idle);
    }

    #[test]
    fn aggregate_pauses_on_new_work_and_sweeps_if_any_indeterminate() {
        let mut state = ActivityState::default();
        let first = state.start();
        let second = state.start();
        state.update(first, ProgressUpdate::determinate(3, 4));
        state.update(second, ProgressUpdate::determinate(1, 2));
        assert!((state.snapshot(0).progress - 0.625).abs() < 1e-6);
        let third = state.start();
        state.update(third, ProgressUpdate::determinate(0, 4));
        assert!((state.snapshot(0).progress - 0.625).abs() < 1e-6);
        state.update(first, ProgressUpdate::determinate(4, 4));
        assert!((state.snapshot(0).progress - 0.625).abs() < 1e-6);
        state.update(third, ProgressUpdate::determinate(4, 4));
        assert!((state.snapshot(0).progress - 5.0 / 6.0).abs() < 1e-6);
        state.update(third, ProgressUpdate::indeterminate());
        let swept = state.snapshot(0);
        assert_eq!(swept.mode, ProgressMode::Indeterminate);
        assert_eq!(swept.active_count, 3);
        state.finish(first, 0);
        state.finish(second, 0);
        assert_eq!(state.snapshot(0).active_count, 1);
        assert_eq!(state.snapshot(0).mode, ProgressMode::Indeterminate);
        state.finish(third, 0);
        assert_eq!(state.snapshot(0).phase, RequestPhase::Completing);
        assert_eq!(state.snapshot(COMPLETION_FADE_MS).phase, RequestPhase::Idle);
    }

    #[test]
    fn counts_clamp_and_unknown_ids_and_send_are_ignored() {
        fn assert_send<T: Send>() {}
        assert_send::<RequestActivityGuard>();
        let mut state = ActivityState::default();
        let id = state.start();
        state.update(id + 100, ProgressUpdate::determinate(9, 9));
        assert_eq!(state.snapshot(0).mode, ProgressMode::Indeterminate);
        state.finish(id + 100, 0);
        assert_eq!(state.active.len(), 1);
        state.update(id, ProgressUpdate::determinate(20, 10));
        let clamped = state.snapshot(0);
        assert_eq!((clamped.completed, clamped.total), (Some(10), Some(10)));
        assert_eq!(clamped.progress, 1.0);
        state.finish(id, 0);
        state.finish(id, 0);
        assert_eq!(state.snapshot(0).phase, RequestPhase::Completing);
    }
}
