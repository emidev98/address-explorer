//! Static parity coverage for the browser worker endpoint surface.
//!
//! The test compiles the manifest on the host and compares it with the source
//! lists in the dispatcher, the special handlers, and the web wrappers. It
//! does not need a WASM runtime.

#[path = "../../crates/web-worker/src/endpoints.rs"]
mod endpoints;

use std::collections::BTreeSet;

fn quoted_endpoints(source: &str) -> BTreeSet<&str> {
    source
        .split('"')
        .skip(1)
        .step_by(2)
        .filter(|value| {
            let mut parts = value.split('.');
            let (Some(namespace), Some(name), None) = (parts.next(), parts.next(), parts.next())
            else {
                return false;
            };
            let valid = |part: &str| {
                !part.is_empty()
                    && part
                        .chars()
                        .all(|character| character.is_ascii_lowercase() || character == '_')
            };
            valid(namespace) && valid(name)
        })
        .collect()
}

fn manifest_endpoints() -> BTreeSet<&'static str> {
    endpoints::ENDPOINTS
        .iter()
        .map(|(endpoint, _)| *endpoint)
        .collect()
}

fn special_endpoints() -> BTreeSet<&'static str> {
    manifest_endpoints()
        .into_iter()
        .filter(|endpoint| endpoint.starts_with("data.") || endpoint.starts_with("encryption."))
        .collect()
}

fn web_endpoints() -> BTreeSet<&'static str> {
    [
        include_str!("web/addresses.rs"),
        include_str!("web/catalogs.rs"),
        include_str!("web/data.rs"),
        include_str!("web/encryption.rs"),
        include_str!("web/exchanges.rs"),
        include_str!("web/flow.rs"),
        include_str!("web/health.rs"),
        include_str!("web/prices.rs"),
        include_str!("web/session.rs"),
        include_str!("web/settings.rs"),
        include_str!("web/transactions.rs"),
    ]
    .into_iter()
    .flat_map(quoted_endpoints)
    .collect()
}

#[test]
fn manifest_endpoints_are_unique_and_classified() {
    let manifest = manifest_endpoints();
    assert_eq!(manifest.len(), endpoints::ENDPOINTS.len());
    for (endpoint, write) in endpoints::ENDPOINTS {
        assert_eq!(endpoints::is_write(endpoint), *write, "{endpoint}");
    }
    assert!(!endpoints::is_write("unknown.endpoint"));
}

#[test]
fn dispatch_arms_match_the_manifest() {
    let dispatch = quoted_endpoints(include_str!("../../crates/web-worker/src/rpc.rs"));
    let expected: BTreeSet<_> = manifest_endpoints()
        .difference(&special_endpoints())
        .copied()
        .collect();
    assert_eq!(dispatch, expected);
}

#[test]
fn special_handlers_match_the_manifest() {
    let worker = quoted_endpoints(include_str!("../../crates/web-worker/src/worker.rs"));
    assert_eq!(worker, special_endpoints());
}

#[test]
fn web_wrappers_cover_the_worker_surface() {
    let web = web_endpoints();
    let expected: BTreeSet<_> = manifest_endpoints()
        .difference(&BTreeSet::from(["health.get"]))
        .copied()
        .collect();
    assert_eq!(web, expected);
}
