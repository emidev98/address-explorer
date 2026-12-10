# How Exchange Reconciliation Works

Reconciliation links a withdrawal or deposit in an imported exchange ledger to
the cached on-chain transaction that carried the funds. The link stores evidence
(`hash`, `amount_date`, or `manual`) and a state on the ledger row. It never
changes ledger amounts, fees, or the provider balance.

The engine has three parts:

| Layer | File | Role |
| --- | --- | --- |
| Pure scoring | `src/domain/exchange/matching.rs` | Scores candidates and decides a match without SQL, clocks, or network |
| Orchestration | `src/application/exchanges.rs` | Loads context, validates addresses, seeds claims, persists |
| Subsets | `v_*` views (`0023_reconciliation_views.sql`) | Read-only role, flow, counterparty, reuse, and price projections |

Weights, tolerances, and the minimum match score are settings
(`Settings → On-chain Linking`). Exact hashes bypass all weights and the
minimum.

## 1. Data flow

```mermaid
flowchart TD
    CSV[CSV export] --> PARSE[Parse + BTC-only + fingerprint dedupe]
    PARSE --> VALIDATE["Status/network filter<br/>counterparty + txid extraction<br/>checksum validation"]
    VALIDATE --> MATCH
    LEDGER[Ledger row] --> MATCH
    VIEWS["v_transaction_flow + role views<br/>windowed, capped loader"] --> MATCH
    CTX["v_exchange_ledger_enriched<br/>counterparty, provider, reuse,<br/>price deviation"] --> MATCH
    MATCH --> UNM[Unmatched]
    MATCH --> HASH[HashMatch]
    MATCH --> ADM[AmountDateMatch]
    UNM & HASH & ADM --> DB[(exchange_transactions)]
    VIEWS --> LIST[Ranked candidate list]
    LIST -->|human picks| MAN[ManualMatch] --> DB
```

Only withdrawals and deposits are linkable. Buy/sell rows stay unmatched.

## 2. Evidence

The loader selects rows with any wallet, exchange, or external movement:
confirmed candidates inside a bounded window around the ledger row, plus
pending candidates from the last 24 hours. It caps at 5,000 rows, orders
provider-related rows first and then by recency, dedupes by txid, and keeps the
lowest cached id. The window uses `idx_transactions_block_time`. Each candidate
carries role, provider, movement, fee-rate, change, and price context.

| Signal | Source | Notes |
| --- | --- | --- |
| Exact hash | `tx_hash` | Definitive; ignores claims |
| Counterparty | validated `address`/`source` from `raw_data`/description | Deposit = input, withdrawal = output |
| Counterparty reuse | `v_exchange_account_counterparties` | Same account + type, ≥ 2 uses |
| Provider match | role views | Any input/output of the account provider |
| Wallet destination | role views | Withdrawal pays a local wallet |
| Direction | role views | Same-provider spend, wallet spend/receive, external fallback |
| Amount | ledger amount vs wallet/exchange/external aggregates | Tolerance default 5,000 sats |
| Fee netting | ledger fee + on-chain fee | Sign-aware, no ± probe |
| Timestamp | ledger time vs block time | Gaussian, 168 h default, 3× cutoff |
| Transaction shape | input/output counts, equal outputs | CoinJoin, batch, consolidation penalties |
| Price plausibility | `v_exchange_ledger_price` | Implied vs stored USD price; neutral when absent |
| Fee plausibility | actual vs implied on-chain fee | Neutral when not computable |
| Change | input/output address overlap | Small positive signal |
| Pending | `confirmed = 0` | Penalized by weight; no separate floor |

Weak candidates are capped at `0.999`; exact hashes score `1.0`.

## 3. Automatic matching

```mermaid
flowchart TD
    START([Ledger row]) --> TYPE{Withdrawal or Deposit?}
    TYPE -->|No| UNM[Unmatched]
    TYPE -->|Yes| HASH{Exact cached txid?}
    HASH -->|Yes| HM[HashMatch]
    HASH -->|64-hex but uncached| UNM
    HASH -->|No or non-txid| SCAN[Score every unclaimed windowed candidate]
    SCAN --> THRESHOLD{"Unique highest score<br/>at or above the minimum?"}
    THRESHOLD -->|Yes, unique| AM[AmountDateMatch]
    THRESHOLD -->|Equal top or below| UNM
```

The minimum match score is the only automatic gate; the score already reflects
direction, ownership/familiarity, provider, amount, timestamp, and pending
evidence. Equal top scores (to the displayed three decimals) stay unmatched.

Amount/date matching is one-to-one per account. Claims seed from manual links,
then from matches made in the same pass. A claimed transaction is skipped unless
the current or claiming row is an intentional duplicate. Newest rows are
processed first.

## 4. Import

The parser normalizes BTC/XBT to satoshis and stores every source column in
`raw_data`. Before matching, the import:

1. skips failed/canceled rows and non-Bitcoin networks when present;
2. recovers a 64-hex txid from `raw_data`/description when no tx hash exists;
3. extracts the direction-aware counterparty and validates its checksum;
4. compares against existing fingerprints and claims.

A failed parse of an extra column never fails the file. The import summary
reports inserted, duplicates, auto-linked, and skipped non-BTC counts.

## 5. Triggers and persistence

```mermaid
sequenceDiagram
    participant U as User / import
    participant S as ExchangeService
    participant R as Repository
    participant M as matching
    participant DB as SQLite

    U->>S: reconcile(account) or import CSV
    S->>R: list rows, load settings
    S->>R: load windowed candidates + context
    S->>M: match_transaction(row, candidates, context)
    M-->>S: MatchResult
    S->>R: update_match_states() in one transaction
    DB-->>S: commit + provider balance refresh
```

ManualMatch rows are skipped and preserved. Automatic links are recomputed and
may be replaced or reset when the cache changes. Reconcile can run for one row,
one account, or a selection; each account is independent and partial failures are
summarized.

## 6. States

| State | Meaning | Reconcile |
| --- | --- | --- |
| `Unmatched` | No link or weak/ambiguous evidence | recomputed |
| `HashMatch` | Ledger txid equals a cached txid | recomputed |
| `AmountDateMatch` | Unique highest score at or above the minimum | recomputed |
| `ManualMatch` | Human choice | skipped |

Transitions: `Unmatched → HashMatch/AmountDateMatch/ManualMatch`, any automatic
state `→ Unmatched` when evidence disappears, `ManualMatch → Unmatched` on clear.

## 6.1 Indexing an on-chain gap

When a deposit or withdrawal has no cached candidates, the link dialog offers
**Index 1h on-chain window**. It never links or reconciles automatically and
never changes ledger amounts, fees, dates, or the match state.

- A valid uncached `tx_hash` is fetched exactly first.
- Otherwise the validated counterparty is walked; without one, up to twenty
  stored provider addresses are walked in order.
- Only confirmed transactions with `block_time` in the inclusive
  `[timestamp, timestamp + 1h]` window are persisted, at most 100 pages per
  address.
- A missing transaction anchor is stored as an unclassified address; existing
  address statistics are untouched.
- A rate limit or the page cap keeps the pages fetched so far and reports a
  warning. One failing address does not stop the others.
- Empty windows insert no address. The dialog refreshes its candidates only
  when something was fetched.

## 7. Failures and limits

- A valid-looking uncached txid stays unmatched instead of falling back.
- Two equal top scores stay unmatched.
- Missing price, rate, or fee is neutral, never a reject.
- Wrong checksum, failed status, and non-BTC network are skipped.
- Candidate cap is 5,000; the window is 3× the timestamp tolerance.
- The link dialog shows evidence chips (counterparty, provider, wallet
  destination, change, consolidation, pending, price) and at most 10
  candidates.
- Only `Withdrawal` and `Deposit` rows are linkable.

## 8. Source index

| What | Where |
| --- | --- |
| Minimum, weights, scoring, selection | `src/domain/exchange/matching.rs` |
| Orchestration, import validation, claims | `src/application/exchanges.rs` |
| Candidate/context loaders | `src/data/repositories/exchanges.rs` |
| Read-only views | `src/data/migrations/0023_reconciliation_views.sql` |
| Persistence | `src/data/repositories/exchanges.rs` (`set_link`, `update_match_states`) |
| Settings | `src/data/repositories/settings.rs`, `src/screens/settings/on_chain_linking.rs` |
| Picker UI and evidence chips | `src/components/exchanges/link_dialog.rs` |
