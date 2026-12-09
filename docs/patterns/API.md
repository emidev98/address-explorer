# API and transport patterns

Native controllers, remote forwarding, web wrappers, worker RPC, versioning,
CORS, and session boundaries. Related:
[`CONTRIBUTING.md` §5.8](../../CONTRIBUTING.md#58-fullstack-and-hydration-boundaries),
[§5.15](../../CONTRIBUTING.md#515-backend-selection-web-modes-and-api-versioning),
and [§6.6](../../CONTRIBUTING.md#66-browser-local-sqlite-web-local-mode).

---

### PAT-API-001 — Give every server function an explicit route

**Status:** Required
**Applies to:** `src/api/**`
**Rule:** A remote-capable server function **MUST** carry an explicit
`#[get]`, `#[post]`, `#[put]`, or `#[delete]` absolute `/api/...` route. Anonymous
`#[server]` paths **MUST NOT** be used.
**Why:** The route is the contract shared by native forwarding and the web client.
**Canonical:** `src/api/prices.rs:14-22` — explicit `#[get]` route.
**Reject when:** the route is implicit or missing `/api`.
**Verify:** route grep and the parity review.
**Related:** `CONTRIBUTING.md` §5.15.
**Approved by:** `CONTRIBUTING.md` §5.15.

### PAT-API-002 — Forward first through the remote macro

**Status:** Required
**Applies to:** `src/api/**`
**Rule:** The first statement in a remote-capable native body **MUST** be the
matching `remote_get!`, `remote_post!`, `remote_put!`, or `remote_delete!`.
**Why:** One macro keeps query/body keying, headers, and blocked-backend handling
central.
**Canonical:** `src/api/prices.rs:17` — `remote_get!` before the service call.
**Reject when:** a body hand-builds `remote::call` without a timeout reason.
**Verify:** review the first statement.
**Related:** `CONTRIBUTING.md` §5.15.
**Approved by:** `CONTRIBUTING.md` §5.15.

### PAT-API-003 — Open once and call one service

**Status:** Required
**Applies to:** `src/api/**`
**Rule:** A native controller **MUST** call `open_database()` once and one
application service operation. It **MUST NOT** contain SQL, transactions, or a
second workflow.
**Why:** The controller stays a transport adapter.
**Canonical:** `src/api/transactions.rs:14-18` — one open, one service call.
**Reject when:** the controller loops, branches on domain state, or opens twice.
**Verify:** review call count and service tests.
**Related:** `CONTRIBUTING.md` §7.2.
**Approved by:** `CONTRIBUTING.md` §7.2.

### PAT-API-004 — Translate errors once at the boundary

**Status:** Required
**Applies to:** `src/api/**`, `crates/web-worker/src/rpc.rs`
**Rule:** Domain and service errors **MUST** become `ServerFnError` or the
worker string error exactly once, at the transport boundary, using the user-safe
message. Raw SQL, IO, or stack detail **MUST NOT** reach the UI.
**Why:** One translation point keeps the wire envelope consistent.
**Canonical:** `src/api/addresses.rs:18-21` — service error to `ServerFnError`.
**Reject when:** an inner layer imports `ServerFnError` or a controller prints a
raw source.
**Verify:** endpoint error test and review.
**Related:** `CONTRIBUTING.md` §5.5, §8.2.
**Approved by:** `CONTRIBUTING.md` §8.2.

### PAT-API-005 — Mirror the contract in the web wrapper

**Status:** Required
**Applies to:** `src/api/web/**`
**Rule:** A web wrapper **MUST** keep the native public name, argument order,
types, endpoint id, method, path, query keys, and body keys. A path argument
needed by the worker **MAY** also appear in the payload.
**Why:** Screens must not branch on transport.
**Canonical:** `src/api/web/addresses.rs:8-16` — same signature and keys.
**Reject when:** the wrapper omits or renames an argument, uses another method,
or changes the path.
**Verify:** native/wrapper pair review and the parity list.
**Related:** `CONTRIBUTING.md` §5.8, §5.15.
**Approved by:** `CONTRIBUTING.md` §5.15.

### PAT-API-006 — Mirror the dispatch and classify writes

**Status:** Required
**Applies to:** `crates/web-worker/src/rpc.rs`, `crates/web-worker/src/worker.rs`
**Rule:** Every endpoint **MUST** have one dispatch arm that decodes typed
arguments, calls one service, and encodes JSON. Every write **MUST** appear in
`is_write` and await the commit barrier before success.
**Why:** A missing arm breaks Local mode; a missing write flag reports success
before IndexedDB commits.
**Canonical:** `crates/web-worker/src/rpc.rs:80-131` — arm shape; `crates/web-worker/src/rpc.rs:30-69`
— write classification; `crates/web-worker/src/worker.rs:261-270` — barrier and broadcast.
**Reject when:** a write endpoint is absent from `is_write` or business logic
appears in the dispatcher.
**Verify:** dispatch tests and a two-tab manual check.
**Related:** `CONTRIBUTING.md` §6.6.
**Approved by:** `CONTRIBUTING.md` §6.6.

### PAT-API-007 — Set an explicit timeout for a long transfer

**Status:** Required
**Applies to:** `src/api/data.rs`, `src/api/macros.rs`
**Rule:** A backup export, import, or reset **MUST** use
`remote_post_with_timeout!` with `DATA_TRANSFER_TIMEOUT`. Ordinary calls **MUST**
use the default macro.
**Why:** A ten-minute transfer cannot use the fifteen-second default.
**Canonical:** `src/api/macros.rs:87-113` — timeout macro;
`src/api/data.rs:58-64` — clear endpoint call.
**Reject when:** a long endpoint uses the default timeout or hand-writes the
request.
**Verify:** review the macro and timeout constant.
**Related:** `CONTRIBUTING.md` §5.15, §6.7.
**Approved by:** `CONTRIBUTING.md` §6.7.

### PAT-API-008 — Keep the public, version, CORS, and session boundaries ordered

**Status:** Required
**Applies to:** `src/main.rs`, `src/api/version.rs`, `src/api/cors.rs`, `src/security/session.rs`
**Rule:** CORS **MUST** be the outermost layer, followed by headers, rate limit,
session, body limit, and version guard. Health, status, setup, unlock, and CA
download **MUST** stay public; every other data endpoint **MUST** require the
session and matching API version.
**Why:** Error responses need CORS headers and preflight must precede the version
guard.
**Canonical:** `src/main.rs:94-104` — layer order;
`src/security/session.rs:67-115` — public allowlist.
**Reject when:** a new layer is inserted outside the order, a data path becomes
public, or a wildcard origin is introduced.
**Verify:** table-driven middleware tests and the CORS/manual matrix.
**Related:** `CONTRIBUTING.md` §5.15.
**Approved by:** `CONTRIBUTING.md` §5.15.

### PAT-API-009 — Parse a path enum before the service call

**Status:** Variant
**Applies to:** `src/api/**`
**Use when:** one endpoint family takes a closed path discriminator.
**Do not use when:** the path segment is a free identifier.
**Rule:** The path value **MUST** parse into the domain enum before the service
call; an unknown value fails at the boundary.
**Why:** The service never receives a raw discriminator.
**Canonical:** `src/api/catalogs.rs:20-24,30-34` — `parse_kind`.
**Reject when:** the service matches the raw path string.
**Verify:** unknown-kind test.
**Related:** `CONTRIBUTING.md` §5.12.
**Approved by:** `CONTRIBUTING.md` §5.12.

### PAT-API-010 — Keep local health local

**Status:** Variant
**Applies to:** `src/api/web/health.rs`
**Use when:** web Local mode needs the same health shape without a worker call.
**Do not use when:** the report needs server TLS or database state.
**Rule:** The local wrapper **MUST** return the app version, current API version,
and no TLS fingerprint, matching the native public fields.
**Why:** Health is public and must answer before a session exists.
**Canonical:** `src/api/web/health.rs:7-16`.
**Reject when:** Local health opens the database or claims a remote server.
**Verify:** Local and Remote health wrapper tests.
**Related:** `CONTRIBUTING.md` §5.15.
**Approved by:** `CONTRIBUTING.md` §5.15.

### PAT-API-011 — Back wrappers and dispatch with the registry

**Status:** Planned
**Applies to:** `src/domain/endpoint.rs`, `src/api/**`, `src/api/web/**`, `crates/web-worker/src/rpc.rs`
**Rule:** Once `EndpointSpec` lands, the web wrapper **MUST** take its method and
path from the registry, the worker **MUST** match on the registry id, and
`is_write` **MUST** derive from `EndpointSpec.write`.
**Why:** One entry makes all four transport surfaces mechanically consistent.
**Canonical:** pending; follow-up [#77](https://github.com/emidev98/address-explorer/issues/77).
**Transitional:** keep the native attribute, web wrapper, worker arm, and
`is_write` entry in sync in the same pull request.
**Reject when:** a surface stores its own endpoint list after adoption.
**Verify:** registry parity test (PAT-TEST-010).
**Related:** `CONTRIBUTING.md` §5.15, §9.
**Approved by:** [#73](https://github.com/emidev98/address-explorer/issues/73).

### PAT-API-012 — Put vault and data operations behind services

**Status:** Planned
**Applies to:** `src/api/data.rs`, `src/api/encryption.rs`, `src/application/**`
**Rule:** Once the service seam lands, controllers **MUST NOT** call
`data::vault` or crypto/session orchestration directly. One application service
operation owns each export, import, reset, setup, unlock, rekey, and lock.
**Why:** Controllers then stay thin and the workflow is testable without HTTP.
**Canonical:** pending; follow-up [#77](https://github.com/emidev98/address-explorer/issues/77).
**Transitional:** direct `data::vault` calls are allowed only in the two
controllers and must be registered as deviations.
**Reject when:** a new controller adds a vault call or crypto branch.
**Verify:** controller test and call-graph review.
**Related:** `CONTRIBUTING.md` §7.2.
**Approved by:** [#73](https://github.com/emidev98/address-explorer/issues/73).

## Known deviations

| Path:line | Competing shape | Canonical replacement | Follow-up |
| --- | --- | --- | --- |
| `src/api/data.rs:10-20,35-45` | Hand-written forwarding instead of the timeout macro. | PAT-API-002, PAT-API-007 | [#77](https://github.com/emidev98/address-explorer/issues/77) |
| `src/api/encryption.rs:24-55,178-219` | Controller owns crypto queue, backoff, and token issuance. | PAT-API-003, PAT-API-012 | [#77](https://github.com/emidev98/address-explorer/issues/77) |
| `src/api/data.rs:21,49,65` | Direct `data::vault` calls. | PAT-API-012 | [#77](https://github.com/emidev98/address-explorer/issues/77) |
| `src/api/web/exchanges.rs:155-159` vs `src/api/exchanges.rs:208-213` | Path argument repeated in the worker body but absent from native. | PAT-API-005 | [#77](https://github.com/emidev98/address-explorer/issues/77) |
| `src/api/tls.rs:6-9` | No web wrapper for `/api/tls/ca`. | PAT-API-005 | [#77](https://github.com/emidev98/address-explorer/issues/77) |
| `src/api/web/common.rs:100-116` | `web_post_query!` has no call site. | PAT-API-005 | [#77](https://github.com/emidev98/address-explorer/issues/77) |
| `src/api/remote.rs:147-153,276-282` | Duplicate native/WASM error-envelope structs. | PAT-API-004 | [#77](https://github.com/emidev98/address-explorer/issues/77) |
| `CONTRIBUTING.md:1329` | No automated endpoint parity test. | PAT-API-006, PAT-TEST-010 | [#77](https://github.com/emidev98/address-explorer/issues/77) |
| `src/api/remote.rs:202` | WASM remote client ignores `_timeout`. | PAT-API-007 | [#77](https://github.com/emidev98/address-explorer/issues/77) |
| `crates/web-worker/src/rpc.rs:443-451` | `session.status` returns bare `Null`; `health.get` is unused. | PAT-API-008, PAT-API-010 | [#77](https://github.com/emidev98/address-explorer/issues/77) |
