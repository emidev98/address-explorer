# Security patterns

Key derivation, vault state, sessions, backup safety, private files, TLS, CORS,
headers, and policy activation. Related:
[`CONTRIBUTING.md` §3.1](../../CONTRIBUTING.md#31-currency-model-and-default-fiat-conversion),
[§5.15](../../CONTRIBUTING.md#515-backend-selection-web-modes-and-api-versioning),
[§6.7](../../CONTRIBUTING.md#67-database-backup-import-and-reset), and
[§8.4](../../CONTRIBUTING.md#84-dependencies-side-effects-and-privacy).

---

### PAT-SEC-001 — Use the fixed Argon2id raw-key contract

**Status:** Required
**Applies to:** `src/data/encryption.rs`, `crates/web-worker/src/db.rs`
**Rule:** The key **MUST** derive from Argon2id V0x13 with 64 MiB, three passes,
one lane, a 32-byte output, and the 16-byte public SQLCipher salt. The raw key
**MUST** be applied in SQLCipher raw-key mode before any schema read.
**Why:** Every target must derive the same key and open the same database.
**Canonical:** `src/data/encryption.rs:15-20,113-127`;
`src/data/database.rs:257-271` — key pragma order.
**Reject when:** parameters, salt length, or pragma order change without a
compatibility plan.
**Verify:** derivation vector and encrypted-open test.
**Related:** `CONTRIBUTING.md` §6.7.
**Approved by:** `CONTRIBUTING.md` §6.7.

### PAT-SEC-002 — Zeroize secrets and redact debug

**Status:** Required
**Applies to:** `src/domain/secret.rs`, `src/data/encryption.rs`, `src/security/**`, `crates/web-worker/src/**`
**Rule:** A password, key, or token **MUST** live in `Zeroizing` memory and its
`Debug` **MUST** redact the value. A plain `String` **MUST NOT** be the only copy
of a password.
**Why:** A crash dump or debug line must not expose the secret.
**Canonical:** `src/domain/secret.rs:12-61`; `src/data/encryption.rs:46-58,99-103`.
**Reject when:** a new secret derives `Debug` unredacted or is logged.
**Verify:** redaction test and review.
**Related:** `CONTRIBUTING.md` §8.4.
**Approved by:** `CONTRIBUTING.md` §8.4.

### PAT-SEC-003 — Keep the vault fail-closed

**Status:** Required
**Applies to:** `src/data/vault.rs`, `crates/web-worker/src/vault.rs`
**Rule:** The vault **MUST** be `NeedsSetup`, `Locked`, or `Unlocked`. A locked
or uninitialized vault **MUST** refuse data access. A damaged encrypted header
**MUST** stay locked. Unlock **MUST** verify the password even when the vault is
already open.
**Why:** No path may serve data without the key.
**Canonical:** `src/data/vault.rs:39-43,140-158,264-269`.
**Reject when:** a missing key opens plaintext or a repeated unlock skips
verification.
**Verify:** locked, wrong-password, and repeated-unlock tests.
**Related:** `CONTRIBUTING.md` §5.15, §6.7.
**Approved by:** `CONTRIBUTING.md` §6.7.

### PAT-SEC-004 — Keep one constant-time session

**Status:** Required
**Applies to:** `src/security/session.rs`
**Rule:** Unlock **MUST** issue one random bearer token, replacing the previous
one. Validation **MUST** compare in constant time. Lock, timeout, reset, and a
401 **MUST** clear it. The vault timer **MUST** be the only session lifetime.
**Why:** One token prevents two clients from sharing one process vault.
**Canonical:** `src/security/session.rs:21-59,129-138`.
**Reject when:** a second token, a non-constant compare, or a second clock
appears.
**Verify:** replacement, malformed-token, and clear tests.
**Related:** `CONTRIBUTING.md` §5.15.
**Approved by:** `CONTRIBUTING.md` §5.15.

### PAT-SEC-005 — Guard long operations from the idle lock

**Status:** Required
**Applies to:** `src/data/vault.rs`, `crates/web-worker/src/vault.rs`
**Rule:** A long database operation **MUST** hold an `OperationGuard` (or the
worker equivalent) so the idle timer cannot drop the key mid-flight.
**Why:** A lock inside a write can leave a partial operation and a stuck screen.
**Canonical:** `src/data/vault.rs:64-75,304-318`; worker
`crates/web-worker/src/vault.rs:99-111`.
**Reject when:** export, import, reset, or a migration-sized write runs without
the guard.
**Verify:** an operation longer than the timeout stays unlocked.
**Related:** `CONTRIBUTING.md` §6.2, §6.7.
**Approved by:** `CONTRIBUTING.md` §6.7.

### PAT-SEC-006 — Precheck, validate, and roll back a backup

**Status:** Required
**Applies to:** `src/data/backup.rs`, `src/data/vault.rs`, `crates/web-worker/src/worker.rs`
**Rule:** Import **MUST** reject empty input, check the header, authenticate,
run integrity, `user_version`, `setting`, schema, migration-chain, and foreign-key
checks, keep the live database as a safety copy, and restore it on any failure.
The configured size cap **MUST** apply on every target.
**Why:** A malformed or newer backup must not destroy working data.
**Canonical:** `src/data/vault.rs:523-662`;
`src/data/backup.rs:203-245,468-499`.
**Reject when:** validation, the safety copy, or the cap is skipped.
**Verify:** round-trip, invalid-file, newer-schema, and rollback tests.
**Related:** `CONTRIBUTING.md` §6.7.
**Approved by:** `CONTRIBUTING.md` §6.7.

### PAT-SEC-007 — Write private files atomically

**Status:** Required
**Applies to:** `src/security/files.rs`
**Rule:** A database, key, or certificate file **MUST** be created 0600 inside a
0700 directory, written to a private temporary sibling, flushed, renamed, and
restricted again. Plaintext copies **MUST** be best-effort overwritten before
unlink.
**Why:** A partial or world-readable secret file leaks data.
**Canonical:** `src/security/files.rs:53-74,108-132`.
**Reject when:** `fs::write` creates a secret directly or a mode is omitted on
Unix.
**Verify:** permission test on Unix.
**Related:** `CONTRIBUTING.md` §6.7, §8.4.
**Approved by:** `CONTRIBUTING.md` §8.4.

### PAT-SEC-008 — Keep the transport boundary hard

**Status:** Required
**Applies to:** `src/main.rs`, `src/security/tls.rs`, `src/security/headers.rs`, `src/api/cors.rs`
**Rule:** A non-loopback server **MUST** serve TLS. CORS **MUST** use the
explicit `ADDRESS_EXPLORER_CORS_ORIGINS` list and be the outermost layer. The
hardening headers and the ordered session/version guards **MUST** apply to every
response.
**Why:** There is no wildcard CORS or cleartext network default.
**Canonical:** `src/main.rs:75-104`; `src/api/cors.rs:9-54`; `src/security/headers.rs:10-53`.
**Reject when:** `*` CORS, cleartext non-loopback, or a layer inside CORS appears.
**Verify:** preflight, unlisted-origin, and header tests.
**Related:** `CONTRIBUTING.md` §5.15.
**Approved by:** `CONTRIBUTING.md` §5.15.

### PAT-SEC-009 — Validate, persist, then activate policy

**Status:** Required
**Applies to:** `src/security/policy.rs`, `src/application/settings.rs`
**Rule:** A policy save **MUST** validate the candidate, persist it, and only then
swap the in-memory policy. Load **MUST** clamp corrupt stored values and write
the defaults back.
**Why:** An invalid policy must never become active.
**Canonical:** `src/security/policy.rs:54-78`; `src/domain/security_settings.rs:82-215`.
**Reject when:** the in-memory value changes before the save or load trusts raw
stored numbers.
**Verify:** invalid-save and corrupt-load tests.
**Related:** `CONTRIBUTING.md` §5.15.
**Approved by:** `CONTRIBUTING.md` §5.15.

### PAT-SEC-010 — Move derivation off the async thread

**Status:** Required
**Applies to:** `src/api/encryption.rs`, `src/data/vault.rs`
**Rule:** An Argon2 derivation longer than a trivial call **MUST** run inside
`spawn_blocking` behind the shared semaphore. The permit **MUST** be held for the
work.
**Why:** Argon2 blocks the async executor and multiplies memory under load.
**Canonical:** `src/application/encryption.rs:33-48`.
**Reject when:** setup, unlock, rekey, export, or import derives inline on the
runtime thread.
**Verify:** concurrency test and review.
**Related:** `CONTRIBUTING.md` §5.6.
**Approved by:** `CONTRIBUTING.md` §5.6.

### PAT-SEC-011 — Keep the browser safety copy in memory

**Status:** Variant
**Applies to:** `crates/web-worker/src/worker.rs`
**Use when:** a browser import or clear needs a rollback copy.
**Do not use when:** the worker can stream a safe on-disk copy.
**Rule:** The previous encrypted database **MUST** stay in memory until the new
one commits; a failed restore **MUST** lock rather than serve unknown state.
**Why:** The VFS has no separate durable safety file.
**Canonical:** `crates/web-worker/src/worker.rs:632-737`.
**Reject when:** the safety copy is written to a public VFS name or dropped
before commit.
**Verify:** failed-import rollback test.
**Related:** `CONTRIBUTING.md` §6.7.
**Approved by:** `CONTRIBUTING.md` §6.7.

### PAT-SEC-012 — Keep the documented CSP trade-off

**Status:** Variant
**Applies to:** `src/security/headers.rs`
**Use when:** Wasm and the vendored ECharts require evaluation.
**Do not use when:** the runtime drops one of the needs.
**Rule:** The CSP **MUST** keep `wasm-unsafe-eval`, `unsafe-eval`,
`style-src 'unsafe-inline'`, and a documented rationale.
**Why:** A stricter CSP breaks the app; an undocumented looseness invites drift.
**Canonical:** `src/security/headers.rs:10-21`.
**Reject when:** a directive is relaxed or removed without a rendered-app check.
**Verify:** app boot, chart render, and CSP header test.
**Related:** `CONTRIBUTING.md` §5.10.
**Approved by:** `CONTRIBUTING.md` §5.10.

### PAT-SEC-013 — Redact the unlock token in debug

**Status:** Planned
**Applies to:** `src/domain/encryption.rs`
**Rule:** `UnlockResult` **MUST** redact `session_token` in `Debug` while keeping
the plain JSON field.
**Why:** The token is a bearer credential.
**Canonical:** pending; follow-up [#81](https://github.com/emidev98/address-explorer/issues/81).
**Transitional:** do not print `UnlockResult` with `{:?}`.
**Reject when:** a new debug line prints the token.
**Verify:** redaction test.
**Related:** `CONTRIBUTING.md` §8.4.
**Approved by:** [#73](https://github.com/emidev98/address-explorer/issues/73).

### PAT-SEC-014 — Enforce the browser import cap

**Status:** Planned
**Applies to:** `crates/web-worker/src/worker.rs`
**Rule:** Browser import **MUST** enforce `max_backup_bytes` before decoding and
restoring, matching native and server import.
**Why:** A large file can exhaust browser memory.
**Canonical:** pending; follow-up [#81](https://github.com/emidev98/address-explorer/issues/81).
**Transitional:** rely on the browser decode limit and report the failure.
**Reject when:** an oversized import reaches the VFS.
**Verify:** oversized-import test.
**Related:** `CONTRIBUTING.md` §6.7.
**Approved by:** [#73](https://github.com/emidev98/address-explorer/issues/73).

### PAT-SEC-015 — Re-verify the password on browser unlock

**Status:** Planned
**Applies to:** `crates/web-worker/src/worker.rs`
**Rule:** Browser unlock **MUST** derive and compare the key even when the vault
is already unlocked, as native does.
**Why:** A stale tab must not unlock with a wrong password.
**Canonical:** pending; follow-up [#81](https://github.com/emidev98/address-explorer/issues/81).
**Transitional:** the native behavior is the reference.
**Reject when:** an already-unlocked worker returns success without deriving.
**Verify:** wrong-password-while-unlocked test.
**Related:** `CONTRIBUTING.md` §5.15.
**Approved by:** [#73](https://github.com/emidev98/address-explorer/issues/73).

### PAT-SEC-016 — Apply the Argon2 gate everywhere

**Status:** Planned
**Applies to:** `src/data/vault.rs`, `src/api/encryption.rs`, `crates/web-worker/src/worker.rs`
**Rule:** Every Argon2 derivation **MUST** acquire the shared semaphore, including
export/import and the browser worker.
**Why:** The gate is the only memory ceiling.
**Canonical:** pending; follow-up [#81](https://github.com/emidev98/address-explorer/issues/81).
**Transitional:** only setup/unlock/rekey on a pure server are gated.
**Reject when:** a new derivation bypasses the gate.
**Verify:** concurrent-derivation test.
**Related:** `CONTRIBUTING.md` §5.6.
**Approved by:** [#73](https://github.com/emidev98/address-explorer/issues/73).

## Known deviations

| Path:line | Competing shape | Canonical replacement | Follow-up |
| --- | --- | --- | --- |
| `crates/web-worker/src/worker.rs:429-433` | Unlock skips verification when already unlocked. | PAT-SEC-003, PAT-SEC-015 | [#81](https://github.com/emidev98/address-explorer/issues/81) |
| `crates/web-worker/src/worker.rs:599-627` | Browser import has no size cap. | PAT-SEC-006, PAT-SEC-014 | [#81](https://github.com/emidev98/address-explorer/issues/81) |
| `src/domain/encryption.rs:121-126` | `UnlockResult` prints the token in `Debug`. | PAT-SEC-002, PAT-SEC-013 | [#81](https://github.com/emidev98/address-explorer/issues/81) |
| `src/data/vault.rs:482-492,535-536` | Export/import derive outside the semaphore. | PAT-SEC-010, PAT-SEC-016 | [#81](https://github.com/emidev98/address-explorer/issues/81) |
| `src/api/encryption.rs:80-86,128-133` | Desktop/mobile derive inline. | PAT-SEC-010 | [#81](https://github.com/emidev98/address-explorer/issues/81) |
| `src/api/data.rs:65-68`, `src/data/vault.rs:666-671` | Nested `begin_operation`. | PAT-SEC-005 | [#81](https://github.com/emidev98/address-explorer/issues/81) |
| `src/components/encryption.rs:303-310` | “Forgot password?” hidden on a capped server. | PAT-SEC-003, PAT-API-008 | [#81](https://github.com/emidev98/address-explorer/issues/81) |
| `src/backend.rs:136-143` | Web token persists in `sessionStorage`. | PAT-SEC-004 | [#81](https://github.com/emidev98/address-explorer/issues/81) |
| `crates/web-worker/src/worker.rs:616-622,806-812` | Worker passphrases are plain `String`. | PAT-SEC-002 | [#81](https://github.com/emidev98/address-explorer/issues/81) |
| `src/data/backup.rs:385-463,595-600` | `cfg(test)` import duplicates the live path. | PAT-SEC-006 | [#81](https://github.com/emidev98/address-explorer/issues/81) |
| `src/data/backup.rs:155-221` | Source/current schema validators differ. | PAT-SEC-006 | [#81](https://github.com/emidev98/address-explorer/issues/81) |
| `src/api/cors.rs:45-49` | `authorization` header missing from CORS docs. | PAT-SEC-008 | [#81](https://github.com/emidev98/address-explorer/issues/81) |
| `src/api/remote.rs:132-134,261-263` | Remote response bodies are unbounded. | PAT-SEC-008, PAT-CLIENT-003 | [#81](https://github.com/emidev98/address-explorer/issues/81) |
| `src/security/rate_limit.rs:49-53` | Missing `ConnectInfo` collapses to localhost. | PAT-SEC-008 | [#81](https://github.com/emidev98/address-explorer/issues/81) |
| `src/api/encryption.rs:178-219` | Change-password skips unlock backoff. | PAT-SEC-004 | [#81](https://github.com/emidev98/address-explorer/issues/81) |
| `src/main.rs:29-30` | Hardening applies to every server build, including desktop. | PAT-SEC-008 | [#81](https://github.com/emidev98/address-explorer/issues/81) |
