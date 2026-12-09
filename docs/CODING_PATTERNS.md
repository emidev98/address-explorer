# Coding patterns

This page is the normative catalogue of approved code shapes for Address
Explorer. It exists so an implementer can find the pattern to reuse and a
reviewer can reject an unapproved shape without holding the whole
[`CONTRIBUTING.md`](../CONTRIBUTING.md) in memory.

## 1. Normative language

The key words **MUST**, **MUST NOT**, **REQUIRED**, **SHALL**, **SHALL NOT**,
**SHOULD**, **SHOULD NOT**, **RECOMMENDED**, **NOT RECOMMENDED**, **MAY**, and
**OPTIONAL** are interpreted as described in [RFC 2119](https://www.rfc-editor.org/rfc/rfc2119)
as clarified by [RFC 8174](https://www.rfc-editor.org/rfc/rfc8174). Only the
all-uppercase forms carry those meanings. [`CONTRIBUTING.md` §1](../CONTRIBUTING.md#1-normative-language-rfc-2119--rfc-8174)
remains authoritative for the definition.

## 2. Precedence

When sources disagree, the order is:

1. repository configuration and tests;
2. [`CONTRIBUTING.md`](../CONTRIBUTING.md);
3. this catalogue;
4. local advice, tutorials, and blog posts.

Where this catalogue and `CONTRIBUTING.md` disagree, `CONTRIBUTING.md` wins. A
pattern entry narrows a rule; it never relaxes one.

## 3. Scope

The catalogue covers Rust module and layer shape, validation, SQL and
repository shape, API and worker transport, RSX and component composition,
external clients, tests, and security boundaries. It does not replace the
syntax, tooling, migration, currency, or platform rules in `CONTRIBUTING.md`.

## 4. Status vocabulary

- **Required** — `MUST`. New and changed code follows the entry.
- **Variant** — `MAY`, but only under the entry's **Use when** condition.
- **Planned** — `MUST` once the reference adoption lands. The entry names the
  transitional shape that is allowed until then.
- **Deprecated** — `MUST NOT` in new code. Existing code migrates separately.

## 5. Pattern IDs

Every entry has a stable ID of the form `PAT-<AREA>-NNN`. IDs are cited in the
pull request `Pattern reused` field. Once merged, an ID is never renumbered or
reused. A duplicate is renumbered before review.

## 6. Implementer checklist

- [ ] Search this catalogue and the layer file for the code area first.
- [ ] Reuse the exact pattern and canonical example.
- [ ] Cite every governing PAT-ID in `## Investigation` → `Pattern reused`.
- [ ] If no pattern fits, link a maintainer-approved `[pattern]` issue.
- [ ] Add the tests named by the entry and run the affected gates.
- [ ] If the change touches a known deviation, migrate it when the size allows.

## 7. Reviewer checklist

A reviewer **MUST** request changes when added code introduces a shape with no
PAT-ID and no linked approved `[pattern]` issue.

1. Read `Pattern reused` before reading the diff.
2. Open every cited PAT-ID and confirm the context matches **Applies to**.
3. Confirm every **Rule** and the absence of every **Reject when** condition.
4. If no PAT-ID is cited, confirm the linked pattern issue is approved and the
   catalogue entry is part of the pull request.
5. Confirm the **Verify** test or review check exists.
6. Confirm no new deviation was introduced without a follow-up issue.
7. Confirm legacy code touched by the change was migrated or linked.
8. Confirm no `Deprecated` shape was extended.

## 8. New-pattern process

A new pattern is a code shape not covered by an existing `Applies to` entry, a
new variant, or a deliberate deviation from a **Required** entry.

1. Search this catalogue and open and merged issues.
2. Open an issue titled `[pattern] <imperative name>` with the
   [`agent-proposal`](../.github/ISSUE_TEMPLATE/agent-proposal.yml) template and
   the `needs-spec`, `agent-proposed`, and owning `area:*` labels.
3. Include the problem, at least two evidence paths or one real requirement,
   the options and rejected alternatives, a canonical example, the anti-pattern,
   the tests, the affected paths, and compatibility impact.
4. A maintainer approves by removing `needs-spec`. Approval is not complete
   until the catalogue entry and one canonical adoption merge.
5. The pull request adds the entry, marks it **Required**, **Variant**, or
   **Planned**, and links the issue in **Approved by**.
6. No code may use the new pattern before the issue is approved.

A bug fix that follows an existing pattern needs no issue. A refactor that
changes a pattern does.

## 9. Deprecation

To deprecate a pattern, a pull request changes its status to **Deprecated**,
names the replacement PAT-ID, and opens a migration issue. Existing code may
keep the deprecated shape until the migration issue lands. New code **MUST NOT**
use it.

## 10. Legacy register

Every layer file ends with a **Known deviations** table. New code follows the
canonical entry even when neighbouring code does not. Touching legacy code
**SHOULD** migrate it when the change stays inside the scope budget. There is no
mass-refactor requirement.

A deviation row **MUST** name the path, the competing shape, the replacement
PAT-ID, and a follow-up issue. A deviation is not a licence.

## 11. Layer index

- [Architecture](patterns/ARCHITECTURE.md)
- [Domain](patterns/DOMAIN.md)
- [Data](patterns/DATA.md)
- [API and transport](patterns/API.md) — added in the follow-up PR
- [UI](patterns/UI.md) — added in the follow-up PR
- [External clients](patterns/CLIENTS.md) — added in the follow-up PR
- [Tests](patterns/TESTS.md) — added in the follow-up PR
- [Security](patterns/SECURITY.md) — added in the follow-up PR

## 12. Legacy follow-up issues

- Architecture: [#74](https://github.com/emidev98/address-explorer/issues/74)
- Domain: [#75](https://github.com/emidev98/address-explorer/issues/75)
- Data: [#76](https://github.com/emidev98/address-explorer/issues/76)
- API and transport: [#77](https://github.com/emidev98/address-explorer/issues/77)
- UI: [#78](https://github.com/emidev98/address-explorer/issues/78)
- External clients: [#79](https://github.com/emidev98/address-explorer/issues/79)
- Tests: [#80](https://github.com/emidev98/address-explorer/issues/80)
- Security: [#81](https://github.com/emidev98/address-explorer/issues/81)

## 13. Success measure

Both catalogue PRs render, every link and canonical path resolves, every PAT-ID
is unique, every deviation has a follow-up issue, and `CONTRIBUTING.md` points
at this page. A reviewer can determine the applicable PAT-ID or the linked
approved issue from the pull request body in under two minutes.

## 14. Pattern entry template

```markdown
### PAT-<AREA>-NNN — <imperative name>

**Status:** Required | Variant | Planned | Deprecated
**Applies to:** `<glob>`
**Rule:** <RFC 2119 statement(s).>
**Why:** <one or two sentences.>
**Canonical:** `<path>:<line>` `<symbol>` — <why this is the example.>
**Reject when:** <conditions.>
**Verify:** <test or review check.>
**Related:** `CONTRIBUTING.md` §N.
**Approved by:** <existing §N | issue URL>.
```

A **Variant** additionally carries **Use when:** and **Do not use when:**. A
**Planned** entry additionally carries **Transitional:** and a follow-up issue.
Every entry has at least one existing canonical path except a **Planned** entry,
whose reference may be marked pending.
