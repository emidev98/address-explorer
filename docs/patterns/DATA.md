# Data patterns

Connection ownership, SQL shape, transactions, migrations, and database tests.
Related: [`CONTRIBUTING.md` §6](../../CONTRIBUTING.md#6-sqlite-and-rusqlite-conventions),
[§9](../../CONTRIBUTING.md#9-tests-and-quality-gates), and
[`src/data/AGENTS.md`](../../src/data/AGENTS.md).

---

### PAT-DATA-001 — Keep one database owner

**Status:** Required
**Applies to:** `src/data/**`, `crates/web-worker/src/db.rs`
**Rule:** One owning value **MUST** hold the connection behind the repository
boundary. Access **MUST** go through `connection()`. Native services **MUST**
clone the shared handle, and the worker **MUST** be the only browser owner.
Errors **MUST** preserve the SQLite or IO source.
**Why:** SQLite allows one writer; ownership plus a mutex serializes access and
keeps locking off the UI.
**Canonical:** `src/data/database.rs:47-57,210-214` — `Database` and
`connection()`.
**Reject when:** a connection is stored in a signal, a statement crosses the
worker port, or a second browser connection opens.
**Verify:** review ownership and `cargo test` for the affected data feature.
**Related:** `CONTRIBUTING.md` §6.1, §6.2.
**Approved by:** `CONTRIBUTING.md` §6.2.

### PAT-DATA-002 — Keep one repository per aggregate

**Status:** Required
**Applies to:** `src/data/repositories/**`
**Rule:** Repositories **MUST** be the only place SQL appears. Each repository
**MUST** cover one entity or aggregate and return domain types.
**Why:** One SQL home makes query review and schema changes traceable.
**Canonical:** `src/data/repositories/prices.rs:1-6` — SQL isolated to one
aggregate.
**Reject when:** SQL appears in a screen, service, client, or API controller.
**Verify:** grep SQL keywords outside `src/data/repositories`; review.
**Related:** `CONTRIBUTING.md` §6.3, §7.2.
**Approved by:** `CONTRIBUTING.md` §6.3.

### PAT-DATA-003 — Select explicit columns

**Status:** Required
**Applies to:** `src/data/repositories/**`
**Rule:** Every query **MUST** enumerate its columns. `SELECT *` **MUST NOT** be
used.
**Why:** Schema dependencies stay visible in review.
**Canonical:** `src/data/repositories/prices.rs:51-62` — explicit columns.
**Reject when:** a new query uses `*` or a row index without a named list.
**Verify:** grep `SELECT *`; review.
**Related:** `CONTRIBUTING.md` §6.3.
**Approved by:** `CONTRIBUTING.md` §6.3.

### PAT-DATA-004 — Bind values and share the placeholder helper

**Status:** Required
**Applies to:** `src/data/repositories/**`
**Rule:** Every value **MUST** be bound with `?N`, `:name`, `params!`, or
`named_params!`. An `IN (...)` list **MUST** use `repositories::placeholders`
and `params_from_iter`.
**Why:** Binding removes injection and quoting bugs.
**Canonical:** `src/data/repositories/addresses.rs:416-429` — bound list;
`src/data/repositories/mod.rs:15-21` — the helper.
**Reject when:** a value is interpolated with `format!` or a second placeholder
helper appears.
**Verify:** grep `format!` in repositories and `verify-agent.sh`.
**Related:** `CONTRIBUTING.md` §6.3.
**Approved by:** `CONTRIBUTING.md` §6.3.

### PAT-DATA-005 — Use a sort allowlist enum

**Status:** Required
**Applies to:** `src/data/repositories/**`
**Rule:** A sortable table **MUST** own an enum with `from_key` and a private
`order_expression`. Client input **MUST NOT** reach `ORDER BY`.
**Why:** The enum is the allowlist and the typed storage class stays explicit.
**Canonical:** `src/data/repositories/prices.rs:8-37` — `PriceSortColumn`.
**Reject when:** a sort direction or column is formatted from a raw string.
**Verify:** unknown-key rejection and ordering tests.
**Related:** `CONTRIBUTING.md` §5.11, §6.3.
**Approved by:** `CONTRIBUTING.md` §5.11.

### PAT-DATA-006 — Map rows in one function

**Status:** Required
**Applies to:** `src/data/repositories/**`
**Rule:** A repository **MUST** map `rusqlite::Row` to a domain type in one
private function. Rows, statements, and connection details **MUST NOT** cross
the boundary.
**Why:** One mapper keeps column indexes and parsing in one reviewable place.
**Canonical:** `src/data/repositories/catalogs.rs:94-108` — `provider_from_row`.
**Reject when:** a caller receives a row or repeats column indexes.
**Verify:** repository tests assert the domain value.
**Related:** `CONTRIBUTING.md` §6.3, §7.4.
**Approved by:** `CONTRIBUTING.md` §6.3.

### PAT-DATA-007 — Use an Immediate transaction for multi-statement writes

**Status:** Required
**Applies to:** `src/data/repositories/**`
**Rule:** A logical change with more than one statement **MUST** use
`transaction_with_behavior(TransactionBehavior::Immediate)` and commit
explicitly. A single-statement write **MAY** stand alone.
**Why:** Immediate acquires the writer before reads and avoids upgrade failures.
**Canonical:** `src/data/repositories/addresses.rs:370-402` — immediate
transaction with explicit commit.
**Reject when:** a deferred transaction wraps a read-then-write, or two writes
commit separately.
**Verify:** transaction test and review of every statement in the block.
**Related:** `CONTRIBUTING.md` §6.4.
**Approved by:** `CONTRIBUTING.md` §6.4.

### PAT-DATA-008 — Expose cross-repository work through `_tx`

**Status:** Required
**Applies to:** `src/data/repositories/**`
**Rule:** A repository operation another repository must call inside its
transaction **MUST** have a `_tx` variant taking `&Transaction`. The coordinator
**MUST** be the outer repository or service and **MUST NOT** nest transactions.
**Why:** Nested transactions do not exist in SQLite; a shared transaction keeps
one atomic unit.
**Canonical:** `src/data/repositories/exchanges.rs:313-351` —
`refresh_provider_balance_tx`, called from `addresses.rs:395-400`.
**Reject when:** a `_tx` function opens a connection or transaction.
**Verify:** a test covers rollback of the whole logical change.
**Related:** `CONTRIBUTING.md` §6.4, §7.5.
**Approved by:** `CONTRIBUTING.md` §6.4.

### PAT-DATA-009 — Share the list and count WHERE fragment

**Status:** Required
**Applies to:** `src/data/repositories/**`
**Rule:** A filtered listing **MUST** define one `WHERE` constant used by both
the page query and the count query.
**Why:** Pagination totals cannot disagree with the page.
**Canonical:** `src/data/repositories/prices.rs:38-42` — `LIST_WHERE`.
**Reject when:** list and count copy the predicates.
**Verify:** a test with a filter asserts page and total agree.
**Related:** `CONTRIBUTING.md` §5.11.
**Approved by:** `CONTRIBUTING.md` §5.11.

### PAT-DATA-010 — Append idempotent migrations only

**Status:** Required
**Applies to:** `src/data/migrations/**`, `src/data/migrations.rs`
**Rule:** A shipped migration **MUST NOT** be edited. New schema **MUST** append
the next `00NN_` file, register it last, use idempotent SQL, and update the
schema tests and `docs/DATABASE.md`.
**Why:** Fresh and upgraded databases must converge without replaying edits.
**Canonical:** `src/data/migrations.rs:40-142` — ordered list;
`migrations.rs:338-381` — numbering and idempotency tests.
**Reject when:** a migration is renumbered, inserted, or made destructive
without a strategy.
**Verify:** fresh-database, upgrade, and data-survival tests.
**Related:** `CONTRIBUTING.md` §6.5.
**Approved by:** `CONTRIBUTING.md` §6.5.

### PAT-DATA-011 — Use isolated database fixtures

**Status:** Required
**Applies to:** `src/data/**`, `src/application/**`
**Rule:** Repository tests **MUST** use `Database::open_in_memory()`. A test
that needs disk **MUST** use a unique temporary directory with a `Drop` cleanup.
**Why:** Tests stay hermetic and parallel-safe.
**Canonical:** `src/data/database.rs:196-211` — in-memory helper;
`src/data/backup.rs:610-632` — RAII temporary directory.
**Reject when:** a test reads the developer database, home directory, or a fixed
path.
**Verify:** run the test twice in parallel.
**Related:** `CONTRIBUTING.md` §6.1, §9.
**Approved by:** `CONTRIBUTING.md` §9.

### PAT-DATA-012 — Configure every connection deliberately

**Status:** Required
**Applies to:** `src/data/database.rs`, `crates/web-worker/src/db.rs`
**Rule:** Every connection **MUST** enable foreign keys, set the intentional
busy timeout, apply `secure_delete` where supported, and open the file with
owner-only permissions before migrations run.
**Why:** Schema invariants and privacy depend on connection pragmas.
**Canonical:** `src/data/database.rs:149-162` — open sequence and pragmas.
**Reject when:** a new connection skips foreign keys, permissions, or migration
order.
**Verify:** connection tests and a fresh open.
**Related:** `CONTRIBUTING.md` §6.1, §6.5.
**Approved by:** `CONTRIBUTING.md` §6.5.

### PAT-DATA-013 — Let a single write stand alone

**Status:** Variant
**Applies to:** `src/data/repositories/**`
**Use when:** the operation is exactly one statement and needs no read before or
after it.
**Do not use when:** a second statement, read, or `_tx` call joins the change.
**Rule:** The statement **MUST** still bind every value and return a domain
result.
**Why:** An explicit transaction adds noise when SQLite already makes one
statement atomic.
**Canonical:** `src/data/repositories/settings.rs:209-216` — bound upsert.
**Reject when:** a later change adds a second statement without adding a
transaction.
**Verify:** review statement count.
**Related:** `CONTRIBUTING.md` §6.4.
**Approved by:** `CONTRIBUTING.md` §6.4.

### PAT-DATA-014 — Seed through a Rust migration

**Status:** Variant
**Applies to:** `src/data/seeds.rs`, `src/data/migrations.rs`
**Use when:** a large checked-in dataset must be imported during migration.
**Do not use when:** the rows are a few fixed reference values that belong in an
SQL `_data` file.
**Rule:** The seed **MUST** be a `Migration::Seed` entry, bind values, use
`INSERT OR IGNORE`, and fail when the expected row count is short.
**Why:** Large data stays out of the migration SQL while the same linear version
sequence runs.
**Canonical:** `src/data/migrations.rs:107-110` — seed entry;
`src/data/seeds.rs:146-165,179-200` — bound idempotent import.
**Reject when:** a seed overwrites user edits or runs outside the migration
transaction.
**Verify:** fresh-database seed test and a re-run idempotency test.
**Related:** `CONTRIBUTING.md` §6.5.1.
**Approved by:** `CONTRIBUTING.md` §6.5.1.

## Known deviations

| Path:line | Competing shape | Canonical replacement | Follow-up |
| --- | --- | --- | --- |
| `src/data/repositories/fiat_rates.rs:63`, `src/data/repositories/prices.rs:255,292` | Deferred transaction wraps a write batch. | PAT-DATA-007 | [#76](https://github.com/emidev98/address-explorer/issues/76) |
| `src/data/repositories/flow.rs:615-617` | Second `placeholders` helper. | PAT-DATA-004 | [#76](https://github.com/emidev98/address-explorer/issues/76) |
| `src/data/database.rs:20-45` | `DatabaseError` stores only a string. | PAT-DATA-001 | [#76](https://github.com/emidev98/address-explorer/issues/76) |
| `src/data/repositories/exchanges.rs:612` | `unwrap_or_else(\|_\| "{}")` hides a JSON error. | PAT-DATA-006 | [#76](https://github.com/emidev98/address-explorer/issues/76) |
| `src/application/transactions.rs:251,342-367`, `src/application/prices/tests.rs:184,345` | SQL in application test helpers. | PAT-DATA-002 | [#76](https://github.com/emidev98/address-explorer/issues/76) |
