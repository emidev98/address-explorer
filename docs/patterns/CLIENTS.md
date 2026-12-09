# External client patterns

Provider module shape, transport limits, typed errors, query encoding, and the
wire-to-domain boundary. Related:
[`CONTRIBUTING.md` §7.2](../../CONTRIBUTING.md#72-layer-responsibilities) and
[§7.4](../../CONTRIBUTING.md#74-where-structs-and-models-live).

---

### PAT-CLIENT-001 — Keep one provider folder

**Status:** Required
**Applies to:** `src/clients/**`
**Rule:** A provider **MUST** be one folder with `config.rs`, `error.rs`,
`http.rs`, `types.rs`, endpoint modules, and a facade `mod.rs`. Transport, wire
types, configuration, and errors **MUST NOT** share a file.
**Why:** One folder per provider keeps the external contract isolated.
**Canonical:** `src/clients/frankfurter/mod.rs:1-35` — the folder and facade.
**Reject when:** a provider adds a second transport, a screen import, or a
domain decision.
**Verify:** folder review and `cargo check`.
**Related:** `CONTRIBUTING.md` §7.2.
**Approved by:** `CONTRIBUTING.md` §7.2.

### PAT-CLIENT-002 — Use one typed provider error

**Status:** Required
**Applies to:** `src/clients/**`
**Rule:** A provider **MUST** have one `thiserror` enum. Transport, JSON, API,
and size-limit failures **MUST** be variants with `#[from]` where a source
exists. A service wraps the enum with `#[from]`.
**Why:** The service can distinguish failures without string matching.
**Canonical:** `src/clients/frankfurter/error.rs:1-10`;
`src/application/addresses.rs:41-42` — service wrapper.
**Reject when:** a provider returns `String` or flattens the source.
**Verify:** provider error tests and service mapping.
**Related:** `CONTRIBUTING.md` §8.2.
**Approved by:** `CONTRIBUTING.md` §8.2.

### PAT-CLIENT-003 — Bound every response read

**Status:** Required
**Applies to:** `src/clients/**`
**Rule:** A provider **MUST** read through `clients::response::read_limited` with
the configured cap. `Content-Length` **MUST** be checked and streamed chunks
**MUST** be counted.
**Why:** A missing or lying length cannot exhaust memory.
**Canonical:** `src/clients/response.rs:4-44`; caller `src/clients/mempool/http.rs:48`.
**Reject when:** `response.bytes()` or `text()` is read unbounded.
**Verify:** `read_limited` tests and the cap caller.
**Related:** `CONTRIBUTING.md` §8.4.
**Approved by:** `CONTRIBUTING.md` §8.4.

### PAT-CLIENT-004 — Derive timeout and cap from policy

**Status:** Required
**Applies to:** `src/application/**`, `src/clients/**`
**Rule:** A client construction **MUST** read the configured external timeout and
response cap from `security::policy` and set both. A builder failure **MUST NOT**
silently fall back to an unconfigured client.
**Why:** The Security policy must actually govern outbound work.
**Canonical:** `src/application/addresses.rs:50-62` — policy-derived config.
**Reject when:** the 30-second default is kept or `unwrap_or_else(|_| Client::new())`
drops the timeout.
**Verify:** config test and review.
**Related:** `CONTRIBUTING.md` §6.7, §8.4.
**Approved by:** `CONTRIBUTING.md` §8.4.

### PAT-CLIENT-005 — Serialize a typed query

**Status:** Required
**Applies to:** `src/clients/**`
**Rule:** Query parameters **MUST** be a typed `Serialize` struct with
`skip_serializing_if` and `#[serde(flatten)]` where needed. A hand-built
`Vec<(&str, String)>` **MAY** be used only for a fixed pair list.
**Why:** The compiler checks the wire names.
**Canonical:** `src/clients/coinmetrics/params.rs:6-118`; caller
`src/clients/coinmetrics/timeseries.rs:26-73`.
**Reject when:** a raw `?k=v` string is concatenated.
**Verify:** serialization test and `RequestBuilder::build` URL assertion.
**Related:** `CONTRIBUTING.md` §7.4.
**Approved by:** `CONTRIBUTING.md` §7.4.

### PAT-CLIENT-006 — Encode every path and query segment

**Status:** Required
**Applies to:** `src/clients/**`
**Rule:** A dynamic path segment **MUST** be encoded with
`encode_path_segment` (or `encode_txid` for a txid) before interpolation.
**Why:** Addresses, hashes, and asset ids contain URL-reserved characters.
**Canonical:** `src/clients/mempool/http.rs:11-32`; caller
`src/clients/mempool/bitcoin/addresses.rs:13,23`.
**Reject when:** `format!` inserts a raw user value into a path.
**Verify:** encoding test with reserved characters.
**Related:** `CONTRIBUTING.md` §7.4.
**Approved by:** `CONTRIBUTING.md` §7.4.

### PAT-CLIENT-007 — Map wire types in the service

**Status:** Required
**Applies to:** `src/application/**`, `src/clients/**`
**Rule:** Wire types **MUST** stay in the provider or service boundary and
**MUST** map to a domain type before use. A repository **MUST NOT** import a
provider wire type.
**Why:** One mapping keeps external schemas out of persistence and UI.
**Canonical:** `src/application/addresses.rs:319-339` — the only mempool address
mapping.
**Reject when:** a repository imports `clients::...::types` or a screen sees a
wire type.
**Verify:** import grep and mapping test.
**Related:** `CONTRIBUTING.md` §7.4.
**Approved by:** `CONTRIBUTING.md` §7.4.

### PAT-CLIENT-008 — Let the service own retry and backoff

**Status:** Required
**Applies to:** `src/application/**`, `src/clients/**`
**Rule:** A client **MUST NOT** sleep or retry. It **MUST** expose the typed
failure; the service decides the backoff, resume point, or warning.
**Why:** A hidden retry multiplies requests and hides a rate limit from the
workflow.
**Canonical:** `src/application/transactions.rs:171-175` — service-level rate
limit handling.
**Reject when:** a client loop sleeps or retries on 429.
**Verify:** failure test and service review.
**Related:** `CONTRIBUTING.md` §7.2, §5.6.
**Approved by:** `CONTRIBUTING.md` §7.2.

### PAT-CLIENT-009 — Put each endpoint family in its own module

**Status:** Variant
**Applies to:** `src/clients/**`
**Use when:** a provider has several independent endpoint families.
**Do not use when:** there is one endpoint.
**Rule:** Each family **MUST** be its own module returning typed values and using
the shared transport handle.
**Why:** A large provider stays navigable without a god module.
**Canonical:** `src/clients/mempool/bitcoin/mod.rs:1-38`.
**Reject when:** one module grows unrelated endpoint functions.
**Verify:** module responsibility review.
**Related:** `CONTRIBUTING.md` §7.1.
**Approved by:** `CONTRIBUTING.md` §7.1.

### PAT-CLIENT-010 — Export through the provider facade

**Status:** Required
**Applies to:** `src/clients/**/mod.rs`
**Rule:** A provider **MUST** re-export only its facade types and functions. A
new public name **MUST** be added explicitly.
**Why:** The provider surface stays reviewable.
**Canonical:** `src/clients/frankfurter/mod.rs:14-35`.
**Reject when:** `pub use endpoint::*` adds a public name.
**Verify:** facade diff and `cargo check`.
**Related:** `CONTRIBUTING.md` §7.6.
**Approved by:** `CONTRIBUTING.md` §7.6.

## Known deviations

| Path:line | Competing shape | Canonical replacement | Follow-up |
| --- | --- | --- | --- |
| `src/data/repositories/transactions.rs:4-7` | Repository imports the mempool `Tx` wire type. | PAT-CLIENT-007 | [#79](https://github.com/emidev98/address-explorer/issues/79) |
| `src/clients/mempool/bitcoin` and `src/clients/mempool/liquid` path builders | Only mempool encodes path segments. | PAT-CLIENT-006 | [#79](https://github.com/emidev98/address-explorer/issues/79) |
| `src/clients/frankfurter/rates.rs:63-90` | Hand-built `Vec<(&str, String)>` query. | PAT-CLIENT-005 | [#79](https://github.com/emidev98/address-explorer/issues/79) |
| `src/clients/frankfurter/http.rs:23`, `src/clients/mempool/http.rs:44`, `src/clients/coinmetrics/http.rs:28` | `unwrap_or_else(|_| Client::new())` drops the timeout. | PAT-CLIENT-004 | [#79](https://github.com/emidev98/address-explorer/issues/79) |
| `src/clients/frankfurter/http.rs:76-81`, `src/clients/mempool/http.rs:87-92`, `src/clients/coinmetrics/http.rs:96-101` | Duplicate `ResponseTooLarge` and `limit_error`. | PAT-CLIENT-002, PAT-CLIENT-003 | [#79](https://github.com/emidev98/address-explorer/issues/79) |
| `src/clients/coinmetrics/config.rs:7-13` | `Debug` prints the API key. | PAT-SEC-002 | [#79](https://github.com/emidev98/address-explorer/issues/79) |
| `src/clients/mempool/http.rs:35`, `src/clients/coinmetrics/http.rs:19` | Constructor signatures differ on the base URL. | PAT-CLIENT-001 | [#79](https://github.com/emidev98/address-explorer/issues/79) |
| `src/clients/mempool/mod.rs:12` | `HttpClient` is public only here. | PAT-CLIENT-010 | [#79](https://github.com/emidev98/address-explorer/issues/79) |
| `src/clients/mod.rs:3-8` | Glob re-exports flatten providers. | PAT-CLIENT-010 | [#79](https://github.com/emidev98/address-explorer/issues/79) |
