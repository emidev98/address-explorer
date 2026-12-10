# Architecture patterns

Layer, dependency, composition, feature-gating, and module-surface shapes.
Related: [`CONTRIBUTING.md` §3](../../CONTRIBUTING.md#3-supported-stack-and-repository-layout),
[§5.1](../../CONTRIBUTING.md#51-dependency-features-and-application-entry-point),
[§7](../../CONTRIBUTING.md#7-single-responsibility-principle-and-module-design), and
[§7.3](../../CONTRIBUTING.md#73-dependency-rule).

---

### PAT-ARCH-001 — Keep one composition root

**Status:** Required
**Applies to:** `src/main.rs`
**Rule:** Module declarations and one-time wiring **MUST** live only in
`src/main.rs`. A module **MUST NOT** declare sibling application modules.
**Why:** One wiring point keeps feature and platform differences visible and
prevents duplicate initialization.
**Canonical:** `src/main.rs:1-18` — every module declaration and cfg gate.
**Reject when:** a new module is declared in `app.rs`, another module, or a
screen; startup order is duplicated.
**Verify:** review: the new module appears under `main.rs` exactly once.
**Related:** `CONTRIBUTING.md` §3.2.
**Approved by:** `CONTRIBUTING.md` §3.2.

### PAT-ARCH-002 — Point dependencies inward

**Status:** Required
**Applies to:** `src/**`
**Rule:** Dependencies **MUST** point controller → service → repository/client →
model. A model **MUST NOT** import an outer layer; services **MUST NOT** import
screens, components, or RSX.
**Why:** Inward dependencies keep domain and service logic testable without
Dioxus or a database.
**Canonical:** `src/domain/mod.rs:1-4` and `src/application/mod.rs:1-7` — the
boundary is stated and the imports obey it.
**Reject when:** SQL, HTTP, RSX, Dioxus, or an outer layer appears in an inner
layer.
**Verify:** review imports plus `cargo check` for the affected feature.
**Related:** `CONTRIBUTING.md` §7.3.
**Approved by:** `CONTRIBUTING.md` §7.3.

### PAT-ARCH-003 — Keep controllers to one service call

**Status:** Required
**Applies to:** `src/api/**`, event handlers in `src/components/**`, `src/screens/**`
**Rule:** A controller **MUST** parse input, open the database when native, call
exactly one service operation, and translate the result. Business rules and SQL
**MUST NOT** appear in the controller.
**Why:** Thin controllers keep the same use case reusable across native, worker,
and remote transports.
**Canonical:** `src/api/addresses.rs:18-21` — one service call and one error
translation.
**Reject when:** a controller branches on domain state, loops over rows, or runs
a transaction itself.
**Verify:** review: one service call per endpoint or handler.
**Related:** `CONTRIBUTING.md` §7.2.
**Approved by:** `CONTRIBUTING.md` §7.2.

### PAT-ARCH-004 — One service use case per public function

**Status:** Required
**Applies to:** `src/application/**`
**Rule:** Each public service function **MUST** express one user-visible use
case in domain vocabulary and orchestrate the repositories and clients it
needs. A function that needs "and" in its name **SHOULD** be split.
**Why:** One use case per function gives controllers and tests a stable seam.
**Canonical:** `src/application/addresses.rs:76-128` — `addresses_overview`
orchestrates one read use case.
**Reject when:** a public function mixes unrelated workflows or exposes
repository details.
**Verify:** review name and call graph; service tests cover the use case.
**Related:** `CONTRIBUTING.md` §7.5.
**Approved by:** `CONTRIBUTING.md` §7.5.

### PAT-ARCH-005 — Inject substitutable side effects as parameters

**Status:** Variant
**Applies to:** `src/application/**`
**Use when:** a service needs a clock, network call, or random source that a
test or another backend must replace.
**Do not use when:** the dependency is concrete and needs no substitution.
**Rule:** The service **MUST** accept the side effect as a narrow closure or
trait parameter and the composition root **MUST** supply the production
implementation.
**Why:** A narrow seam avoids a framework and keeps the service testable.
**Canonical:** `src/application/prices/resolution.rs:42-49` — fetch closures;
production wiring at `src/application/prices/mod.rs:154-162`.
**Reject when:** the service constructs a network client inline solely for a
test seam, or a trait exists for a single trivial call.
**Verify:** a unit test substitutes the parameter without a network.
**Related:** `CONTRIBUTING.md` §7.3.
**Approved by:** `CONTRIBUTING.md` §7.3.

### PAT-ARCH-006 — Gate platforms through narrow cfg modules

**Status:** Required
**Applies to:** `src/**`, `crates/**`
**Rule:** Platform-specific APIs **MUST** sit behind a narrow module or
`cfg`/`cfg_attr` gate. A broad module **MUST NOT** be compiled only to hide one
platform call.
**Why:** Narrow gates keep unsupported code out of the WASM and mobile builds
and make the platform contract reviewable.
**Canonical:** `src/api/mod.rs:18-81` — module-name swap by cfg; `src/security/mod.rs:4-19`
— server-only security modules.
**Reject when:** `std::fs`, `dirs`, a native path, or a platform API appears
without a gate in browser code.
**Verify:** `cargo check` for web and native; browser checks in
`scripts/verify-agent.sh`.
**Related:** `CONTRIBUTING.md` §5.1, §10.
**Approved by:** `CONTRIBUTING.md` §10.

### PAT-ARCH-007 — Hide process-global state behind accessors

**Status:** Variant
**Applies to:** `src/backend.rs`, `src/data/vault.rs`, `src/security/**`
**Use when:** exactly one process-wide value must exist for the process lifetime.
**Do not use when:** the value can be passed through the call graph cheaply.
**Rule:** The static **MUST** be private behind a `LazyLock`, `OnceLock`, or
equivalent, and access **MUST** go through named functions that return owned
values or guards.
**Why:** Accessors keep lock order, poison handling, and test resets in one
place.
**Canonical:** `src/security/policy.rs:25-57` — private `CURRENT` behind
`current`, `replace`, and `reset_to_defaults`.
**Reject when:** a public static is mutated directly or a screen owns a global.
**Verify:** review: no direct static access outside the defining module.
**Related:** `CONTRIBUTING.md` §5.4, §8.4.
**Approved by:** `CONTRIBUTING.md` §8.4.

### PAT-ARCH-008 — Re-export through an explicit facade

**Status:** Required
**Applies to:** `src/components/mod.rs`, `src/clients/**/mod.rs`
**Rule:** A module facade **MUST** re-export only the types and functions its
callers need. New public items **MUST** be added explicitly; glob re-exports
**SHOULD NOT** be used.
**Why:** An explicit surface makes renames and dependency checks visible.
**Canonical:** `src/components/mod.rs:33-75` — explicit component surface.
**Reject when:** `pub use module::*` adds a new public name without review.
**Verify:** review the facade diff; `cargo check` for the affected feature.
**Related:** `CONTRIBUTING.md` §7.6.
**Approved by:** `CONTRIBUTING.md` §7.6.

### PAT-ARCH-009 — Central endpoint registry

**Status:** Planned
**Applies to:** `src/domain/endpoint.rs`, `src/api/**`, `src/api/web/**`, `crates/web-worker/src/rpc.rs`
**Rule:** Every endpoint **MUST** have one registry entry with `id`, method,
path template, and write flag. Native attributes stay literal; a test **MUST**
compare attributes, web wrappers, worker arms, and write flags against the
registry.
**Why:** Hand-maintained endpoint lists drift and a missing `is_write` skips the
commit barrier.
**Canonical:** pending — target type:
`EndpointSpec { id: &'static str, method: EndpointMethod, path: &'static str, write: bool }`.
**Transitional:** the native route attribute, web wrapper, worker arm, and
`is_write` entry are updated together in the same pull request; follow-up [#77](https://github.com/emidev98/address-explorer/issues/77).
**Reject when:** one of the four lists is updated without the others.
**Verify:** manual parity review now; registry test after adoption.
**Related:** `CONTRIBUTING.md` §5.15, §9.
**Approved by:** [#73](https://github.com/emidev98/address-explorer/issues/73).

## Known deviations

| Path:line | Competing shape | Canonical replacement | Follow-up |
| --- | --- | --- | --- |
| `src/api/data.rs:21,49,65` | Controllers call `data::vault` directly. | PAT-ARCH-003, PAT-API-012 | [#74](https://github.com/emidev98/address-explorer/issues/74) |
| `src/api/encryption.rs:24-55,178-219` | Controller owns crypto queue, backoff, and cfg branching. | PAT-ARCH-003 | [#74](https://github.com/emidev98/address-explorer/issues/74) |
| `src/application/settings.rs:97-105`, `src/security/policy.rs:5-6`, `src/data/vault.rs:16` | Application → security → data forms a module cycle. | PAT-ARCH-002, PAT-ARCH-005 | [#74](https://github.com/emidev98/address-explorer/issues/74) |
| `src/clients/mod.rs:3-8` | Glob re-exports flatten three providers. | PAT-ARCH-008 | [#74](https://github.com/emidev98/address-explorer/issues/74) |
| `src/domain/security_settings.rs:7`, `src/domain/secret.rs:7` | Module-wide `allow(dead_code)`. | PAT-ARCH-006 | [#74](https://github.com/emidev98/address-explorer/issues/74) |
