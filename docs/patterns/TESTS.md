# Test patterns

Test location, isolation, determinism, stubs, transport coverage, and test-only
conveniences. Related: [`CONTRIBUTING.md` §9](../../CONTRIBUTING.md#9-tests-and-quality-gates).

---

### PAT-TEST-001 — Keep tests in an inline module

**Status:** Required
**Applies to:** `src/**`, `crates/**`
**Rule:** Unit tests **MUST** live in a `#[cfg(test)] mod tests` at the bottom of
the file they cover. A separate `tests.rs` **MAY** be used only when the module
is too large or already isolated.
**Why:** The test stays beside the contract and compiles only for tests.
**Canonical:** `src/security/session.rs:140-165`.
**Reject when:** a new integration-style test depends on a private helper from
another module or the test module sits at the top.
**Verify:** `cargo test` for the affected feature.
**Related:** `CONTRIBUTING.md` §9.
**Approved by:** `CONTRIBUTING.md` §9.

### PAT-TEST-002 — Use an in-memory database

**Status:** Required
**Applies to:** `src/data/**`, `src/application/**`
**Rule:** A repository or service test **MUST** use `Database::open_in_memory()`.
**Why:** Seeds and disk are skipped and the test is hermetic.
**Canonical:** `src/data/database.rs:196-211`; use
`src/application/transactions.rs:290-296`.
**Reject when:** the test opens the developer database or a fixed file.
**Verify:** run in parallel with the rest of the suite.
**Related:** `CONTRIBUTING.md` §6.1, §9.
**Approved by:** `CONTRIBUTING.md` §9.

### PAT-TEST-003 — Use an RAII temporary directory for disk tests

**Status:** Required
**Applies to:** `src/data/**`
**Rule:** A test that must persist files **MUST** create a unique temporary
directory with a `Drop` cleanup and remove sidecars before removal.
**Why:** The test is parallel-safe and leaves no residue.
**Canonical:** `src/data/backup.rs:610-632`.
**Reject when:** a fixed path, a timestamp-only name, or `temp_dir()` without a
unique suffix is used.
**Verify:** run twice and inspect the temp directory.
**Related:** `CONTRIBUTING.md` §6.1, §9.
**Approved by:** `CONTRIBUTING.md` §9.

### PAT-TEST-004 — Supply clocks and inputs

**Status:** Required
**Applies to:** `src/domain/**`, `src/application/**`
**Rule:** A testable function **MUST** take the current time, date, or ordering
input as a parameter. The test **MUST NOT** read the wall clock or sleep.
**Why:** The result is reproducible.
**Canonical:** `src/domain/date_presets.rs:3-4`; `src/application/prices/resolution.rs:124-131`.
**Reject when:** `now()`, `Instant::now()`, or `sleep` appears in a unit test.
**Verify:** rerun and review imports.
**Related:** `CONTRIBUTING.md` §9.
**Approved by:** `CONTRIBUTING.md` §9.

### PAT-TEST-005 — Stub network I/O with a closure

**Status:** Required
**Applies to:** `src/application/**`, `src/clients/**`
**Rule:** A service test **MUST** replace a network call with a closure stub and
assert the call count. A real HTTP request **MUST NOT** be required.
**Why:** The test runs offline and deterministically.
**Canonical:** `src/application/prices/tests.rs:23-55`.
**Reject when:** the test reaches a provider or depends on a key.
**Verify:** run offline.
**Related:** `CONTRIBUTING.md` §9.
**Approved by:** `CONTRIBUTING.md` §9.

### PAT-TEST-006 — Table-drive a characterization matrix

**Status:** Variant
**Applies to:** `src/domain/**`
**Use when:** a scoring or matching rule has many named cases.
**Do not use when:** there are fewer than three cases.
**Rule:** Each case **MUST** carry a name, invariant, inputs, and expected
output; one harness asserts them all.
**Why:** Coverage is visible and a changed score is a deliberate diff.
**Canonical:** `src/domain/exchange/matching.rs:1499-1600`.
**Reject when:** cases are anonymous copies of one assertion.
**Verify:** the matrix runs as one test.
**Related:** `CONTRIBUTING.md` §9.
**Approved by:** `CONTRIBUTING.md` §9.

### PAT-TEST-007 — Gate server-only tests

**Status:** Required
**Applies to:** `src/domain/**`, `src/application/**`
**Rule:** A test that needs `server` APIs **MUST** be gated with
`#[cfg(all(test, feature = "server"))]`.
**Why:** The web and worker builds still compile.
**Canonical:** `src/domain/address.rs:339-340`.
**Reject when:** a bitcoin, rusqlite, or server import appears in an ungated test.
**Verify:** web check and native test.
**Related:** `CONTRIBUTING.md` §4, §9.
**Approved by:** `CONTRIBUTING.md` §9.

### PAT-TEST-008 — Bind a loopback server for transport tests

**Status:** Variant
**Applies to:** `src/api/**`
**Use when:** the real HTTP envelope, headers, or status behavior is under test.
**Do not use when:** a pure serializer test suffices.
**Rule:** Bind `127.0.0.1:0`, read the assigned port, and shut the server down
with the test.
**Why:** No mock crate is needed and the real client runs.
**Canonical:** `src/api/remote.rs:345-352`; `src/api/mod.rs:119-126`.
**Reject when:** a fixed port or an external host is used.
**Verify:** run the transport test.
**Related:** `CONTRIBUTING.md` §9.
**Approved by:** `CONTRIBUTING.md` §9.

### PAT-TEST-009 — Use test-only `unwrap`/`expect`

**Status:** Variant
**Applies to:** `src/**`, `crates/**`
**Use when:** setup or a must-pass assertion fails the test immediately.
**Do not use when:** the test intentionally exercises a fallible path.
**Rule:** `unwrap`/`expect` **MAY** be used. A short
`// allow-unwrap: test setup.` marker **SHOULD** explain the invariant.
**Why:** Test noise drops without hiding production policy.
**Canonical:** `src/security/session.rs:148-150`.
**Reject when:** a production-only file gets an unmarked unwrap because it is
"almost a test".
**Verify:** review and `verify-agent.sh`.
**Related:** `CONTRIBUTING.md` §8.2.
**Approved by:** `CONTRIBUTING.md` §8.2.

### PAT-TEST-010 — Add endpoint-registry parity tests

**Status:** Planned
**Applies to:** `src/domain/endpoint.rs`, `src/api/**`, `crates/web-worker/src/rpc.rs`
**Rule:** Once the registry lands, a test **MUST** compare every native route,
web wrapper, worker arm, and write flag with `ENDPOINTS`; a missing or extra
surface fails.
**Why:** The registry is only useful when drift fails a test.
**Canonical:** pending; follow-up [#77](https://github.com/emidev98/address-explorer/issues/77).
**Transitional:** the manual three-list comparison from `CONTRIBUTING.md` §11.
**Reject when:** an endpoint is added without a parity case.
**Verify:** the parity test itself.
**Related:** `CONTRIBUTING.md` §9.
**Approved by:** [#73](https://github.com/emidev98/address-explorer/issues/73).

## Known deviations

| Path:line | Competing shape | Canonical replacement | Follow-up |
| --- | --- | --- | --- |
| `src/application/transactions.rs:267`, `src/application/prices/tests.rs:15`, `src/application/exchange_fiat.rs:354` | Test `Waker::from_raw` without `// SAFETY:`. | PAT-TEST-001 | [#80](https://github.com/emidev98/address-explorer/issues/80) |
| `src/data/seeds.rs:222-229` | Wall-clock temporary file name. | PAT-TEST-003 | [#80](https://github.com/emidev98/address-explorer/issues/80) |
| `src/data/vault.rs:948-972,1028-1034` | Environment restore does not run on panic. | PAT-TEST-004 | [#80](https://github.com/emidev98/address-explorer/issues/80) |
| `crates/web-worker/tests/` | No dispatch, `is_write`, or parity coverage. | PAT-TEST-010 | [#110](https://github.com/emidev98/address-explorer/issues/110) |
