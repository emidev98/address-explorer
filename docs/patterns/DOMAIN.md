# Domain patterns

Pure values, validation, state machines, outcomes, parsers, and deterministic
tests. Related: [`CONTRIBUTING.md` §7.4](../../CONTRIBUTING.md#74-where-structs-and-models-live),
[§8](../../CONTRIBUTING.md#8-clean-code-standards-for-rust), and
[§9](../../CONTRIBUTING.md#9-tests-and-quality-gates).

---

### PAT-DOMAIN-001 — Use a validated opaque newtype

**Status:** Required
**Applies to:** `src/domain/**`
**Rule:** A value with a format or range invariant **MUST** be a newtype with a
private field and a fallible constructor that validates before construction.
**Why:** Impossible values become unrepresentable once past the boundary.
**Canonical:** `src/domain/date_selection.rs:10-30` — `IsoDate(i64)` parses and
round-trips before it exists.
**Reject when:** a raw string, integer, or float with rules crosses layers, or a
public tuple field can bypass validation.
**Verify:** unit tests for valid, invalid, and boundary inputs.
**Related:** `CONTRIBUTING.md` §8.1, §8.2.
**Approved by:** `CONTRIBUTING.md` §8.2.

### PAT-DOMAIN-002 — Keep state machines private

**Status:** Required
**Applies to:** `src/domain/**`
**Rule:** Multi-step UI or workflow state **MUST** live in a type with private
fields and explicit transition methods. Illegal transitions **MUST** be
impossible or corrected inside the type.
**Why:** A private state machine keeps reversed ranges and skipped phases out of
the view.
**Canonical:** `src/domain/date_selection.rs:300-383` — `DateSelectionDraft`
swaps reversed clicks and exposes only transitions.
**Reject when:** callers assign fields directly or reproduce the transition in a
component.
**Verify:** transition tests including invalid order and repeated actions.
**Related:** `CONTRIBUTING.md` §7.4, §8.1.
**Approved by:** `CONTRIBUTING.md` §8.1.

### PAT-DOMAIN-003 — Give stored keys an enum and stable strings

**Status:** Required
**Applies to:** `src/domain/**`
**Rule:** A stored or wire key **MUST** have a closed enum, a stable `as_str`,
and a fallible `from_value`/`from_key`. Display labels **MUST** use a separate
`label()` method.
**Why:** One key mapping keeps SQLite, JSON, and copy from diverging.
**Canonical:** `src/domain/exchange/mod.rs:24-46` — `ExchangeTxType`; `src/domain/theme.rs:47-53`.
**Reject when:** a raw stored string is compared in a view or repository.
**Verify:** round-trip tests for every variant and an unknown key.
**Related:** `CONTRIBUTING.md` §7.4, §8.1.
**Approved by:** `CONTRIBUTING.md` §7.4.

### PAT-DOMAIN-004 — Return an outcome enum for a required decision

**Status:** Required
**Applies to:** `src/domain/**`
**Rule:** When a successful call can require a caller decision, it **MUST**
return an enum whose variants name the decision. A boolean plus out-of-band data
**MUST NOT** encode it.
**Why:** The caller cannot forget the decision branch.
**Canonical:** `src/domain/catalog/mod.rs:229-235` — deleted versus confirmation
required; `src/domain/exchange/mod.rs:370-375`.
**Reject when:** `bool`, `Option`, or an error string means "ask the user".
**Verify:** exhaustive match in the service and a test per variant.
**Related:** `CONTRIBUTING.md` §8.1.
**Approved by:** `CONTRIBUTING.md` §8.1.

### PAT-DOMAIN-005 — Plan purely before applying

**Status:** Required
**Applies to:** `src/domain/**`
**Rule:** A bulk operation with a preview **MUST** have a pure planner that
returns the preview and the normalized drafts. The apply path **MUST** rerun the
same planner against fresh state.
**Why:** Preview and apply cannot disagree.
**Canonical:** `src/domain/catalog/csv.rs:52-58` — `plan_import`.
**Reject when:** the preview and apply use different parsing or validation.
**Verify:** plan tests plus a service test that reruns the plan.
**Related:** `CONTRIBUTING.md` §5.12, §7.2.
**Approved by:** `CONTRIBUTING.md` §5.12.

### PAT-DOMAIN-006 — Validate and canonicalize at the boundary

**Status:** Required
**Applies to:** `src/domain/**`
**Rule:** External input **MUST** be trimmed, parsed, range-checked, and
canonicalized at the domain or service boundary. Internal code **MUST** rely on
the resulting invariant.
**Why:** One validation point prevents every caller from repeating it.
**Canonical:** `src/domain/address.rs:303-321` — canonical mainnet address;
`src/domain/security_settings.rs:139-215` — range validation.
**Reject when:** validation exists only in an input attribute or view.
**Verify:** tests for canonicalization and out-of-range rejection.
**Related:** `CONTRIBUTING.md` §8.2.
**Approved by:** `CONTRIBUTING.md` §8.2.

### PAT-DOMAIN-007 — Convert units at one point

**Status:** Required
**Applies to:** `src/domain/**`
**Rule:** A unit conversion **MUST** have one named function used by every
import, save, and read path. A second inline conversion **MUST NOT** exist.
**Why:** BTC, satoshi, and fiat errors are otherwise silent.
**Canonical:** `src/domain/exchange/csv.rs:109-122` — `normalize_amount` and
`normalize_fee`.
**Reject when:** `* 100_000_000`, `/ 100_000_000`, or a fee conversion is open-coded.
**Verify:** conversion tests and a grep for the literal factor.
**Related:** `CONTRIBUTING.md` §3.1, §5.17.
**Approved by:** `CONTRIBUTING.md` §3.1.

### PAT-DOMAIN-008 — Share one pure predicate

**Status:** Required
**Applies to:** `src/domain/**`
**Rule:** A rule used by two workflows **MUST** be one `pub(crate)` pure
function with its callers named in the doc comment.
**Why:** Duplicated rules drift.
**Canonical:** `src/domain/flow.rs:221-235` — `is_spendable_output` shared with
reconciliation.
**Reject when:** the same condition is copy-pasted or one side silently differs.
**Verify:** tests for every branch and both call sites.
**Related:** `CONTRIBUTING.md` §8.3.
**Approved by:** `CONTRIBUTING.md` §8.3.

### PAT-DOMAIN-009 — Use a typed domain error

**Status:** Required
**Applies to:** `src/domain/**`
**Rule:** A domain failure that callers branch on **MUST** be an enum or struct
implementing `Display` and `Error`, with one variant or field per branch.
`thiserror` **SHOULD** be used for multi-variant errors.
**Why:** Typed errors keep message copy separate from branching.
**Canonical:** `src/domain/price.rs:244-259` — `PriceError`.
**Reject when:** a caller parses an error string or matches on message text.
**Verify:** tests assert the variant, not only the text.
**Related:** `CONTRIBUTING.md` §8.2.
**Approved by:** `CONTRIBUTING.md` §8.2.

### PAT-DOMAIN-010 — Use a string error only as final UI copy

**Status:** Variant
**Applies to:** `src/domain/**`
**Use when:** a leaf validator produces one final user message and no caller
branches on the failure.
**Do not use when:** the caller retries, maps a field, or selects a different
path.
**Rule:** The message **MUST** be complete, actionable, and tested. The
validator **MUST NOT** discard structured data the caller still needs.
**Why:** A typed enum adds ceremony when the string is already the contract.
**Canonical:** `src/domain/csv.rs:14` — empty-file message; `src/domain/backup.rs:17`.
**Reject when:** a string is parsed or loses a field name.
**Verify:** message test and review of every caller.
**Related:** `CONTRIBUTING.md` §8.2.
**Approved by:** `CONTRIBUTING.md` §8.2.

### PAT-DOMAIN-011 — Scope a validation error to its field

**Status:** Variant
**Applies to:** `src/domain/**`
**Use when:** a form has several fields and the error must appear beside one.
**Do not use when:** the failure has no field.
**Rule:** The error **MUST** carry a typed field identifier and the message, and
**MUST** serialize for the API.
**Why:** The view can place the message without string matching.
**Canonical:** `src/domain/catalog/mod.rs:304-323` — `CatalogValidationError`.
**Reject when:** the view finds the field by searching the message.
**Verify:** a test per field and a view test that renders the error beside it.
**Related:** `CONTRIBUTING.md` §8.2.
**Approved by:** `CONTRIBUTING.md` §8.2.

### PAT-DOMAIN-012 — Choose the parser form by need

**Status:** Variant
**Applies to:** `src/domain/**`
**Use when:** a value has one canonical text form, a stored key, or extra
validation context.
**Do not use when:** standard `FromStr` already expresses the contract.
**Rule:** Use `FromStr` for one canonical text form; `parse` when the parser
needs mode or bounds; `from_value`/`from_key` for stored keys and allowlists. An
inherent `from_str` **MAY** stay only with `#![allow(clippy::should_implement_trait)]`
or a targeted allow. Every parser **MUST** be tested.
**Why:** Predictable names remove four competing spellings.
**Canonical:** `src/domain/date_selection.rs:61-66` (`FromStr`),
`src/domain/exchange/mod.rs:1,35` (allowed inherent `from_str`),
`src/domain/theme.rs:47-53` (`from_value`).
**Reject when:** a new `parse_something` duplicates `FromStr`, or a parser
panics on bad input.
**Verify:** parser tests for valid, invalid, and boundary text.
**Related:** `CONTRIBUTING.md` §8.1.
**Approved by:** `CONTRIBUTING.md` §8.1.

### PAT-DOMAIN-013 — Box a large outcome variant

**Status:** Variant
**Applies to:** `src/domain/**`
**Use when:** one enum variant is much larger than the others and the enum
crosses many calls or is stored in a signal.
**Do not use when:** every variant is similar in size.
**Rule:** Box the large payload at the enum boundary and keep the constructor
typed.
**Why:** It keeps the common enum small without changing semantics.
**Canonical:** `src/domain/address.rs:270-279` — boxed imported result.
**Reject when:** boxing hides a payload that should be a separate call.
**Verify:** size review and the normal variant tests.
**Related:** `CONTRIBUTING.md` §8.1.
**Approved by:** `CONTRIBUTING.md` §8.1.

### PAT-DOMAIN-014 — Make pure tests deterministic

**Status:** Required
**Applies to:** `src/domain/**`
**Rule:** A pure function **MUST** take its clock, ordering seed, or current date
as a parameter. Tests **MUST NOT** read the wall clock or depend on map order.
**Why:** Deterministic inputs make failures reproducible.
**Canonical:** `src/domain/date_presets.rs:3-4` — presets take `today`;
`src/domain/flow.rs:1969-2006` — explicit ordering assertions.
**Reject when:** a test calls `now()`, sleeps, or relies on iteration order.
**Verify:** run the test twice; no clock or sleep import.
**Related:** `CONTRIBUTING.md` §9.
**Approved by:** `CONTRIBUTING.md` §9.

## Known deviations

| Path:line | Competing shape | Canonical replacement | Follow-up |
| --- | --- | --- | --- |
| `src/domain/address.rs:288,309`, `src/domain/csv.rs:14`, `src/domain/security_settings.rs:254` | String errors where callers could branch. | PAT-DOMAIN-009, PAT-DOMAIN-010 | [#75](https://github.com/emidev98/address-explorer/issues/75) |
| `src/domain/exchange/mod.rs:35,65,91` | Inherent `from_str` shadows the trait. | PAT-DOMAIN-012 | [#75](https://github.com/emidev98/address-explorer/issues/75) |
| `src/domain/date_selection.rs:259-299`, `src/domain/security_settings.rs:224-238` | Manual `Display` errors duplicate typed variants. | PAT-DOMAIN-009 | [#75](https://github.com/emidev98/address-explorer/issues/75) |
| `src/backend.rs:290-353` | Poisoned locks use untagged `expect`. | PAT-DOMAIN-014 | [#75](https://github.com/emidev98/address-explorer/issues/75) |
| `src/domain/security_settings.rs:7`, `src/domain/secret.rs:7` | Module-wide `allow(dead_code)`. | PAT-ARCH-006 | [#75](https://github.com/emidev98/address-explorer/issues/75) |
