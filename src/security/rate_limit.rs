//! Per-client request limiting and failed-unlock backoff.
#![allow(dead_code, unused_imports)]

use dioxus::server::axum::{
    extract::{ConnectInfo, Request},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const UNLOCK_FAILURE_THRESHOLD: u32 = 5;
const UNLOCK_BACKOFF_SECS: u64 = 30;
const UNLOCK_BACKOFF_MAX_SECS: u64 = 300;
const API_RATE_BURST: u32 = 50;
const API_REQUESTS_PER_MINUTE: u32 = 60;
const PROGRESS_RATE_BURST: u32 = 20;
const PROGRESS_REQUESTS_PER_SECOND: f64 = 10.0;

struct Bucket {
    tokens: f64,
    last: Instant,
}

static BUCKETS: LazyLock<Mutex<HashMap<IpAddr, Bucket>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static PROGRESS_BUCKETS: LazyLock<Mutex<HashMap<IpAddr, Bucket>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

static UNLOCK: LazyLock<Mutex<UnlockState>> = LazyLock::new(|| Mutex::new(UnlockState::default()));

#[derive(Default)]
struct UnlockState {
    failures: u32,
    blocked_until: Option<Instant>,
}

/// General API rate limiter. Health is exempt so container probes never trip
/// the limiter. The encryption and session status probes are exempt too: the
/// unlock gate polls them before a session exists, so a 429 there would wedge
/// the unlock screen instead of protecting anything.
#[cfg(all(feature = "server", not(any(feature = "desktop", feature = "mobile"))))]
pub async fn layer(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if !path.contains("/api/")
        || path.ends_with("/api/health")
        || path.ends_with("/api/encryption/status")
        || path.ends_with("/api/session/status")
        || request.method() == dioxus::server::axum::http::Method::OPTIONS
    {
        return next.run(request).await;
    }
    let ip = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|connect| connect.0.ip())
        // A missing extension shares a distinct bucket instead of pretending
        // to be loopback, so local traffic keeps its own identity.
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let allowed = if path.contains("/api/progress/") {
        allow_in(
            &PROGRESS_BUCKETS,
            ip,
            PROGRESS_RATE_BURST as f64,
            PROGRESS_REQUESTS_PER_SECOND,
        )
    } else {
        allow_in(&BUCKETS, ip, API_RATE_BURST as f64, refill_per_second())
    };
    if !allowed {
        let body = Json(serde_json::json!({
            "message": "too many requests; retry shortly",
            "code": StatusCode::TOO_MANY_REQUESTS.as_u16(),
            "data": null,
        }));
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(dioxus::server::axum::http::header::RETRY_AFTER, "1")],
            body,
        )
            .into_response();
    }
    next.run(request).await
}

/// Reject an unlock attempt while the global failure backoff is active.
pub fn unlock_allowed() -> Result<(), u64> {
    let mut state = match UNLOCK.lock() {
        Ok(state) => state,
        Err(poisoned) => poisoned.into_inner(),
    };
    let now = Instant::now();
    if let Some(until) = state.blocked_until {
        if until > now {
            return Err(until.duration_since(now).as_secs().max(1));
        }
        state.blocked_until = None;
        state.failures = 0;
    }
    Ok(())
}

/// Record a failed password attempt and start exponential backoff once the
/// configured threshold is reached.
pub fn record_unlock_failure() {
    let mut state = match UNLOCK.lock() {
        Ok(state) => state,
        Err(poisoned) => poisoned.into_inner(),
    };
    state.failures = state.failures.saturating_add(1);
    if state.failures < UNLOCK_FAILURE_THRESHOLD {
        return;
    }
    let extra = state
        .failures
        .saturating_sub(UNLOCK_FAILURE_THRESHOLD)
        .min(6);
    let factor = 1u64 << extra;
    let delay = UNLOCK_BACKOFF_SECS
        .saturating_mul(factor)
        .min(UNLOCK_BACKOFF_MAX_SECS);
    state.blocked_until = Instant::now().checked_add(Duration::from_secs(delay));
}

/// Clear the failure counter after a successful unlock.
pub fn record_unlock_success() {
    let mut state = match UNLOCK.lock() {
        Ok(state) => state,
        Err(poisoned) => poisoned.into_inner(),
    };
    state.failures = 0;
    state.blocked_until = None;
}

fn refill_per_second() -> f64 {
    API_REQUESTS_PER_MINUTE as f64 / 60.0
}

fn allow_in(
    buckets: &Mutex<HashMap<IpAddr, Bucket>>,
    ip: IpAddr,
    capacity: f64,
    refill_per_second: f64,
) -> bool {
    let now = Instant::now();
    let mut buckets = match buckets.lock() {
        Ok(buckets) => buckets,
        Err(poisoned) => poisoned.into_inner(),
    };
    if buckets.len() > 4096 {
        buckets.retain(|_, bucket| now.duration_since(bucket.last) < Duration::from_secs(600));
    }
    let bucket = buckets.entry(ip).or_insert(Bucket {
        tokens: capacity,
        last: now,
    });
    let elapsed = now.duration_since(bucket.last).as_secs_f64();
    bucket.tokens = (bucket.tokens + elapsed * refill_per_second).min(capacity);
    bucket.last = now;
    if bucket.tokens < 1.0 {
        return false;
    }
    bucket.tokens -= 1.0;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::server::axum::{
        body::Body,
        http::{Request, StatusCode},
        middleware,
        routing::get,
        Router,
    };
    use tower::ServiceExt;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn limiter_values_are_fixed() {
        assert_eq!(UNLOCK_FAILURE_THRESHOLD, 5);
        assert_eq!(UNLOCK_BACKOFF_SECS, 30);
        assert_eq!(UNLOCK_BACKOFF_MAX_SECS, 300);
        assert_eq!(API_RATE_BURST, 50);
        assert_eq!(API_REQUESTS_PER_MINUTE, 60);
        assert_eq!(PROGRESS_RATE_BURST, 20);
        assert_eq!(PROGRESS_REQUESTS_PER_SECOND, 10.0);
        assert_eq!(refill_per_second(), 1.0);
    }

    #[cfg(all(feature = "server", not(any(feature = "desktop", feature = "mobile"))))]
    async fn layer_status(path: &str) -> StatusCode {
        let app = Router::new()
            .route(path, get(|| async { StatusCode::OK }))
            .layer(middleware::from_fn(super::layer));
        let request = Request::get(path).body(Body::empty()).expect("request"); // allow-unwrap: test setup.
        app.oneshot(request).await.expect("response").status() // allow-unwrap: test setup.
    }

    #[cfg(all(feature = "server", not(any(feature = "desktop", feature = "mobile"))))]
    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // Serializes the shared limiter bucket.
    async fn layer_limits_after_the_burst_and_exempts_health() {
        let _guard = TEST_LOCK.lock().expect("rate test lock"); // allow-unwrap: test setup.
        for _ in 0..API_RATE_BURST {
            assert_eq!(layer_status("/api/test").await, StatusCode::OK);
        }
        assert_eq!(
            layer_status("/api/test").await,
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(layer_status("/api/health").await, StatusCode::OK);
    }

    #[test]
    fn burst_allows_fifty_then_rejects() {
        let _guard = TEST_LOCK.lock().expect("rate test lock"); // allow-unwrap: test setup.
        let ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10));
        for _ in 0..50 {
            assert!(allow_in(&BUCKETS, ip, API_RATE_BURST as f64, 0.0));
        }
        assert!(!allow_in(&BUCKETS, ip, API_RATE_BURST as f64, 0.0));
    }

    #[test]
    fn progress_budget_is_separate_and_bounded() {
        let _guard = TEST_LOCK.lock().expect("rate test lock"); // allow-unwrap: test setup.
        let ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 20));
        for _ in 0..PROGRESS_RATE_BURST {
            assert!(allow_in(
                &PROGRESS_BUCKETS,
                ip,
                PROGRESS_RATE_BURST as f64,
                0.0
            ));
        }
        assert!(!allow_in(
            &PROGRESS_BUCKETS,
            ip,
            PROGRESS_RATE_BURST as f64,
            0.0
        ));
        for _ in 0..API_RATE_BURST {
            assert!(allow_in(&BUCKETS, ip, API_RATE_BURST as f64, 0.0));
        }
    }

    #[test]
    fn unlock_backoff_starts_on_the_fifth_failure() {
        let _guard = TEST_LOCK.lock().expect("rate test lock"); // allow-unwrap: test setup.
        record_unlock_success();
        for _ in 0..UNLOCK_FAILURE_THRESHOLD - 1 {
            record_unlock_failure();
        }
        assert!(unlock_allowed().is_ok());
        record_unlock_failure();
        let seconds = unlock_allowed().expect_err("blocked"); // allow-unwrap: test setup.
        assert!((UNLOCK_BACKOFF_SECS - 1..=UNLOCK_BACKOFF_SECS).contains(&seconds));

        record_unlock_failure();
        let backed_off = unlock_allowed().expect_err("still blocked"); // allow-unwrap: test setup.
        assert!(backed_off > seconds);

        record_unlock_success();
        assert!(unlock_allowed().is_ok());
    }
}
