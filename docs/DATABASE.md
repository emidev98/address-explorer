# Database schema

Address Explorer stores all persistent data in one SQLite database. The ordered
SQL files in [`src/data/migrations/`](../src/data/migrations/) are the source of
truth; this page is the derived entity-relationship view used for review. Every
schema change **MUST** update this page in the same pull request as the
migration.

The current schema version is `24`, from `CURRENT_SCHEMA_VERSION` in
[`src/data/migrations.rs`](../src/data/migrations.rs). Native and browser
databases run the same migration list. Foreign keys are declared in the schema
but are enforced only when the connection enables `PRAGMA foreign_keys = ON`.

Read-only views are documented in [Views](#views); they are omitted from the
entity-relationship diagram because they hold no rows.

## Entity-relationship diagram

Cardinality is read from the entity nearer the symbol: `||` is exactly one,
`|o` is zero or one, `}o` is zero or many. A dashed line is a logical reference
with no foreign-key constraint.

```mermaid
erDiagram
    setting {
        TEXT key PK
        TEXT value
    }

    exchange_categories {
        INTEGER id PK
        TEXT name
    }

    wallet_categories {
        INTEGER id PK
        TEXT name
    }

    exchanges_types {
        INTEGER id PK
        TEXT name
        TEXT slug
        INTEGER category_id FK "nullable; ON DELETE SET NULL"
        TEXT custody_model "self_custody | custodial | NULL"
        TEXT brand_color "nullable"
    }

    wallets_types {
        INTEGER id PK
        TEXT name
        TEXT slug
        INTEGER category_id FK "nullable; ON DELETE SET NULL"
        TEXT custody_model "self_custody | custodial | NULL"
        TEXT platform "hardware | software | NULL"
        TEXT brand_color "nullable"
    }

    addresses {
        TEXT address PK
        INTEGER chain_funded_txo_count
        INTEGER chain_funded_txo_sum
        INTEGER chain_spent_txo_count
        INTEGER chain_spent_txo_sum
        INTEGER chain_tx_count
        INTEGER mempool_funded_txo_count
        INTEGER mempool_funded_txo_sum
        INTEGER mempool_spent_txo_count
        INTEGER mempool_spent_txo_sum
        INTEGER mempool_tx_count
        TEXT description "nullable"
        INTEGER exchange_id FK "nullable"
        INTEGER wallet_id FK "nullable"
        INTEGER tx_index_rate_limited "0 | 1"
        INTEGER exchange_balance_sats "derived ledger anchor"
    }

    transactions {
        INTEGER id PK
        TEXT address FK "ON DELETE CASCADE"
        TEXT txid
        INTEGER version
        INTEGER locktime
        INTEGER size
        INTEGER weight
        INTEGER fee
        INTEGER confirmed "0 | 1"
        INTEGER block_height "nullable"
        TEXT block_hash "nullable"
        INTEGER block_time "nullable"
        TEXT synced_at
    }

    transaction_inputs {
        INTEGER id PK
        INTEGER transaction_id FK "ON DELETE CASCADE"
        INTEGER input_index
        TEXT prev_txid
        INTEGER prev_vout
        TEXT prevout_scriptpubkey "nullable"
        TEXT prevout_scriptpubkey_asm "nullable"
        TEXT prevout_scriptpubkey_type "nullable"
        TEXT prevout_scriptpubkey_address "nullable"
        INTEGER prevout_value "nullable"
        TEXT scriptsig
        TEXT scriptsig_asm
        INTEGER is_coinbase "0 | 1"
        INTEGER sequence
    }

    transaction_outputs {
        INTEGER id PK
        INTEGER transaction_id FK "ON DELETE CASCADE"
        INTEGER output_index
        TEXT scriptpubkey
        TEXT scriptpubkey_asm
        TEXT scriptpubkey_type
        TEXT scriptpubkey_address "nullable"
        INTEGER value
    }

    historical_prices {
        TEXT symbol PK
        INTEGER close_time PK
        REAL close
    }

    exchange_accounts {
        INTEGER id PK
        TEXT name
        INTEGER provider_id FK "nullable; ON DELETE SET NULL"
        INTEGER created_at
        INTEGER last_imported_at "nullable"
        INTEGER last_modified_at
    }

    exchange_transactions {
        INTEGER id PK
        INTEGER exchange_id FK "ON DELETE CASCADE"
        TEXT fingerprint
        INTEGER timestamp
        TEXT tx_type "buy | sell | reward | withdrawal | deposit | unknown"
        INTEGER amount_sats
        TEXT currency "BTC | XBT"
        REAL fiat_amount "nullable"
        TEXT fiat_currency "nullable"
        REAL fee "nullable; satoshis for BTC/XBT"
        TEXT fee_currency "nullable"
        TEXT tx_hash "nullable"
        TEXT description "nullable"
        TEXT raw_data
        TEXT match_state "hash_match | amount_date_match | manual_match | unmatched"
        TEXT matched_tx_id "logical txid reference"
        TEXT on_chain_txid "logical txid reference"
        TEXT on_chain_source "hash | amount_date | manual | NULL"
        INTEGER on_chain_linked_at "nullable"
        TEXT on_chain_local_addresses "nullable"
        INTEGER is_manually_edited "0 | 1"
        INTEGER is_intentional_duplicate "0 | 1"
        INTEGER created_at
        INTEGER updated_at
    }

    fiat_exchange_rates {
        TEXT base PK
        TEXT quote PK
        TEXT rate_date PK
        REAL rate
        INTEGER fetched_at
    }

    cost_basis_lot {
        INTEGER id PK
        TEXT scope "wallet | exchange | withdrawal"
        TEXT owner_key
        INTEGER transaction_id FK "nullable; ON DELETE CASCADE"
        INTEGER output_index "nullable"
        INTEGER source_id FK "nullable; ON DELETE CASCADE"
        INTEGER sats
        REAL basis_usd "nullable; unit price per BTC"
        TEXT source_kind "fiat | price | withdrawal | short"
        INTEGER source_timestamp
        INTEGER seq
        INTEGER created_at
    }

    exchange_categories |o--o{ exchanges_types : "categorizes"
    wallet_categories |o--o{ wallets_types : "categorizes"
    exchanges_types |o--o{ addresses : "optional exchange owner"
    wallets_types |o--o{ addresses : "optional wallet owner"
    exchanges_types |o--o{ exchange_accounts : "optional provider"
    exchange_accounts ||--o{ exchange_transactions : "owns ledger rows"
    addresses ||--o{ transactions : "caches transactions"
    transactions ||--o{ transaction_inputs : "has inputs"
    transactions ||--o{ transaction_outputs : "has outputs"
    transactions |o--o{ cost_basis_lot : "wallet output lots"
    exchange_transactions |o--o{ cost_basis_lot : "ledger-sourced lots"
    exchange_transactions }o..o{ transactions : "logical reconciliation by txid"
```

`setting`, `historical_prices`, and `fiat_exchange_rates` have no foreign keys.
`setting` is a key/value store, `historical_prices` is keyed by symbol and close
time, and `fiat_exchange_rates` is keyed by base, quote, and rate date.
`historical_prices` is `WITHOUT ROWID`.

## Relationships and deletion behavior

- An address has at most one exchange owner and at most one wallet owner; it may
  also be unclassified. Setting both is rejected by triggers.
- `exchanges_types.category_id` and `wallets_types.category_id` are nullable and
  clear to `NULL` when a category is deleted.
- `exchange_accounts.provider_id` is nullable and clears to `NULL` when a
  provider is deleted. Provider deletion removes the provider's addresses and
  ledger accounts explicitly in one transaction; the address owner foreign keys
  have no `ON DELETE` action.
- Deleting an exchange account cascades to its `exchange_transactions` rows.
  Deleting an address cascades to its `transactions` rows, which cascade to the
  transaction inputs and outputs.
- `exchange_transactions.matched_tx_id` and `on_chain_txid` store a transaction
  txid string, not a row identifier. Reconciliation is a logical link to the
  cached `transactions.txid`; there is no foreign key.
- `addresses.exchange_balance_sats` is derived state. Its aggregate is stored on
  the provider's alphabetically first address and is refreshed in the same
  transaction as every ledger or address change that can affect it.
- `cost_basis_lot` rows cascade away when their wallet transaction
  (`transaction_id`) or source ledger row (`source_id`) is deleted. Provider and
  address mutations rebuild the affected rows in the same transaction;
  `withdrawal` rows are a private allocation trail and never enter the KPI
  totals directly.

## Indexes

Every index below is created idempotently by a migration. Unique indexes carry
domain identities; the rest serve filters, lookups, ordering, and cascade
checks.

| Table | Index | Purpose |
| --- | --- | --- |
| `exchanges_types` | `idx_exchanges_types_slug` (unique) | Stable provider slug |
| `exchanges_types` | `idx_exchanges_types_name_nocase` (unique) | Case-insensitive provider name |
| `exchanges_types` | `idx_exchanges_types_category` | Category filter |
| `wallets_types` | `idx_wallets_types_slug` (unique) | Stable provider slug |
| `wallets_types` | `idx_wallets_types_name_nocase` (unique) | Case-insensitive provider name |
| `wallets_types` | `idx_wallets_types_category` | Category filter |
| `addresses` | `idx_addresses_exchange` | Exchange usage and owner lookups |
| `addresses` | `idx_addresses_wallet` | Wallet usage and owner lookups |
| `transactions` | `idx_transactions_address` | Per-address transaction scans |
| `transactions` | `idx_transactions_txid` | Reverse txid lookup |
| `transactions` | `idx_transactions_block_time` | Flow date range |
| `transaction_inputs` | `idx_transaction_inputs_transaction` | Inputs of one transaction |
| `transaction_inputs` | `idx_transaction_inputs_prevout_scriptpubkey_address` | Reverse prevout lookup |
| `transaction_inputs` | `idx_transaction_inputs_prevout` | Unspent-output outpoint check |
| `transaction_outputs` | `idx_transaction_outputs_transaction` | Outputs of one transaction |
| `transaction_outputs` | `idx_transaction_outputs_scriptpubkey_address` | Reverse output lookup |
| `historical_prices` | `idx_historical_prices_close_time` | All symbols at one close time |
| `exchange_accounts` | `idx_exchange_accounts_provider` | Accounts of one provider |
| `exchange_transactions` | `idx_exchange_transactions_account_fingerprint` | Duplicate detection |
| `exchange_transactions` | `idx_exchange_transactions_account_timestamp` | Account ledger order |
| `exchange_transactions` | `idx_exchange_transactions_matched_txid` | Reconciliation lookup |
| `exchange_transactions` | `idx_exchange_transactions_timestamp` | Flow date range |
| `exchange_transactions` | `idx_exchange_transactions_on_chain_txid` | Reconciliation lookup |
| `cost_basis_lot` | `idx_cost_basis_lot_owner` | Lots and slices of one owner |
| `cost_basis_lot` | `idx_cost_basis_lot_source_time` | Price-range repricing |
| `cost_basis_lot` | `idx_cost_basis_lot_source` | Ledger-sourced lot cleanup |

## Triggers, checks, and uniqueness

- `addresses_owner_either_insert` and `addresses_owner_either_update` abort when
  both `exchange_id` and `wallet_id` are set.
- `exchange_transactions_btc_fee_sats_insert` and
  `exchange_transactions_btc_fee_sats_update` abort when a BTC/XBT fee is
  fractional. BTC/XBT fees are integer satoshis; `amount_sats` is always
  satoshis.
- `exchange_transactions` restricts `tx_type`, `currency`, `match_state`, and
  `on_chain_source` to their documented vocabularies and both boolean columns to
  `0 | 1`.
- `transactions.confirmed` and `transaction_inputs.is_coinbase` are booleans.
- `cost_basis_lot.scope` is `wallet`, `exchange`, or `withdrawal`, and
  `source_kind` is `fiat`, `price`, `withdrawal`, or `short`; the table-level
  check pairs each scope with its allowed keys and requires positive sats on
  wallet and withdrawal rows. `basis_usd` is nullable (unpriced).
- `exchanges_types.custody_model`, `wallets_types.custody_model`, and
  `wallets_types.platform` are constrained to their enums.
- `exchange_accounts.name` must contain a non-blank value; `fiat_exchange_rates.rate`
  must be positive.
- Provider names are unique case-insensitively. Provider slugs, transaction
  `(address, txid)`, transaction input `(transaction_id, input_index)`,
  transaction output `(transaction_id, output_index)`, price
  `(symbol, close_time)`, and fiat rate `(base, quote, rate_date)` are unique.
- SQLite does not index foreign keys automatically; the index table above lists
  the explicit key indexes.

## Reference data

Provider categories, providers, the researched exchange-address catalog, and
the packed BTC/USD series have seed rows. Seed rows are user-owned after their
migration: later migrations do not re-seed providers by name. Missing provider
brand colors are backfilled only where the column is unset, and the catalog seed
resolves providers by name rather than hard-coded identifiers.

`historical_prices` holds the USD reference series plus any default-currency
history materialized by the price service. `fiat_exchange_rates` caches
Frankfurter rates.

## Views

All views are read-only projections created by
`0023_reconciliation_views.sql`; they store no rows and are recreated by the
migration list on every fresh database. None of them is in the ERD.

| View | Purpose | Columns |
| --- | --- | --- |
| `v_address_owner_role` | Classifies every stored address and its activity signal | `address`, `owner_role`, `exchange_provider_id`, `wallet_id`, `wallet_platform`, `wallet_custody`, `exchange_custody`, `activity_role`, `chain_tx_count`, `chain_funded_txo_count` |
| `v_transaction_input_roles` | Spendable inputs with owner role and value | `transaction_id`, `position`, `address`, `role`, `exchange_provider_id`, `wallet_id`, `activity_role`, `value_sats` |
| `v_transaction_output_roles` | Spendable outputs with owner role and value | `transaction_id`, `position`, `address`, `role`, `exchange_provider_id`, `wallet_id`, `activity_role`, `value_sats` |
| `v_transaction_flow` | Per-cached-row aggregates for scoring and shape | `transaction_id`, `txid`, `fee`, `block_time`, `relevant_time`, `confirmed`, `weight`, `fee_rate_sat_vb`, `input_count`, `output_count`, `max_equal_outputs`, wallet/exchange/external received and spent satoshis, `change_address_count` |
| `v_exchange_ledger_enriched` | Ledger row plus provider and direction-aware `raw_data` facts | `transaction_id`, `exchange_id`, `provider_id`, `fingerprint`, `timestamp`, `tx_type`, `amount_sats`, `currency`, `fee`, `fee_currency`, `tx_hash`, `description`, `raw_data`, `match_state`, `counterparty_role`, `counterparty_address`, `network`, `status`, `external_order_id` |
| `v_exchange_account_counterparties` | Reuse count of a counterparty per account and type | `exchange_id`, `counterparty_address`, `tx_type`, `seen_count`, `first_seen_at`, `last_seen_at` |
| `v_exchange_ledger_price` | Implied USD price and deviation against the stored series | `transaction_id`, `timestamp`, `amount_sats`, `fiat_amount`, `fiat_currency`, `usd_price_at_tx`, `implied_usd_price`, `price_deviation` |

`v_transaction_flow` has one row per `transactions.id`, so one txid cached under
several addresses appears several times with identical aggregates. Consumers
dedupe by `txid` and keep the minimum `transaction_id`. `v_transaction_flow`
uses `COALESCE(block_time, unixepoch(synced_at))` as `relevant_time` so pending
rows are orderable; confirmed queries still filter `block_time` to use the
index. Every `raw_data` access is guarded by `json_valid`.

## Keeping this page current

A schema migration is incomplete until this page matches it. In the migration
pull request:

1. Bump the version and follow the migration steps in
   [`CONTRIBUTING.md`](../CONTRIBUTING.md) §6.5.3.
2. Update the Mermaid diagram for every added, removed, or changed table,
   column, key, and relationship.
3. Update the deletion behavior, index, trigger, invariant, and view sections.
4. Update the schema version, table list, and view list in `CONTRIBUTING.md` §12.
5. Preview the Mermaid diagram and check that every table and relationship
   still renders.

Do not edit a shipped migration to make this page match; fix the page and add a
new migration instead.

## Legacy table

`hello_world` was the original smoke-test table and is absent from the
migration list. A database created before its removal may still contain it; it
is unused and **MUST NOT** be dropped by a migration.
