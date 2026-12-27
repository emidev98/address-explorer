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

Weights, tolerances, and the minimum match score are settings in the
**On-chain Linking** dialog on the Exchanges screen. Exact hashes bypass all
gates. The score measures four evidence families only; price, fee, pending, and
CoinJoin are policy gates.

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
| Exact hash | `tx_hash` | Definitive; ignores claims and every gate |
| Counterparty tier | validated `address`/`source` from `raw_data`/description | Deposit = input, withdrawal = output; owned > reused ≥ 2 > external match |
| Flow tier | role views | Same-provider spend, wallet spend/receive, exchange spend, external fallback |
| Amount | ledger amount vs single outputs, fee-netted values, aggregates, net movement | Provenance scale: single output > fee-adjusted > aggregate > change > net movement; tolerance default 5,000 sats |
| Timestamp | ledger time vs block time | Gaussian, 168 h default, 3× cutoff |
| Price plausibility | `v_exchange_ledger_price` | Rejects above 10 % deviation; neutral when absent |
| Fee plausibility | actual vs implied on-chain fee | Rejects outside `0.25..=4.0`; neutral when not computable |
| Pending | `confirmed = 0` | Needs `0.05` above the minimum |
| CoinJoin | input/output counts, equal outputs | Needs `0.05` above the minimum |
| Already linked | claims | Filtered from automatic matching; badge in the picker |
| Change, batch, consolidation | role and count views | Badges and tie-breaks, no score |

Exact hashes score `1.0`; amount/date candidates are rounded to three decimals.

## 3. Automatic matching

```mermaid
flowchart TD
    START([Ledger row]) --> TYPE{Withdrawal or Deposit?}
    TYPE -->|No| UNM[Unmatched]
    TYPE -->|Yes| HASH{Exact cached txid?}
    HASH -->|Yes| HM[HashMatch]
    HASH -->|64-hex but uncached| UNM
    HASH -->|No or non-txid| P{"Price and fee plausible?"}
    P -->|No| UNM
    P -->|Yes| SCAN[Score every unclaimed windowed candidate]
    SCAN --> THRESHOLD{"Best above min<br/>plus pending/CoinJoin bonus?"}
    THRESHOLD -->|No| UNM
    THRESHOLD -->|Yes| MARGIN{"Leads second candidate<br/>by 0.05?"}
    MARGIN -->|No| UNM
    MARGIN -->|Yes| AM[AmountDateMatch]
```

The minimum plus the `0.05` separation margin decides. Pending and CoinJoin
candidates need `0.05` more, clamped at `1.0`. Price and fee gates reject;
missing price or fee is neutral. Equal or close top scores stay unmatched.

Amount/date matching is one-to-one per account. Claims seed from manual links,
then from matches made in the same pass. A claimed transaction is skipped unless
the current or claiming row is an intentional duplicate. Newest rows are
processed first. Confirming **Link anyway** on a reused on-chain transaction
marks that manual link as an intentional duplicate, so later rows may share the
same transaction when the normal score, margin, and policy gates allow it.
Ordinary manual links do not set the flag, and editing or clearing a link
preserves the row's intentional-duplicate flag so ledger duplicate choices are
never silently changed.

Duplicate detection, candidate `is_already_linked` flags, and reconciliation
and import claims are scoped to one exchange account. The same txid linked in
another account is independent: it does not trigger the reuse confirmation,
does not mark that account's candidates as already linked, and does not block
or share claims. Editing or clearing a link in one account never mutates
another account's rows.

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
| `AmountDateMatch` | Unique best score above the minimum and margin | recomputed |
| `ManualMatch` | Human choice | skipped |

Transitions: `Unmatched → HashMatch/AmountDateMatch/ManualMatch`, any automatic
state `→ Unmatched` when evidence disappears, `ManualMatch → Unmatched` on clear.

## 6.1 Indexing an on-chain gap

When a deposit or withdrawal has no cached candidates, the link dialog offers
**Index surrounding blocks**. It never links or reconciles automatically and
never changes ledger amounts, fees, dates, or the match state.

- A valid `tx_hash` is loaded from the cache, or fetched exactly when absent;
  a resolved exact transaction is cached and returned as the exact source.
- Otherwise widening time bands around the row timestamp are scanned inside
  the candidate window (six hours, one day, one week, then the full cutoff).
- Addresses probed are the validated counterparty first, then up to twenty
  stored provider addresses, then stored wallet addresses, deduplicated in
  that order.
- Each address walk starts from the oldest cached confirmed transaction
  involving the address inside the band, or the oldest cached one newer than
  the band, passed as `after_txid`; without a cached cursor it starts at the
  tip.
- Every confirmed transaction on a fetched history page is persisted with its
  inputs and outputs under the walked address before the next page request.
  Pending transactions are not persisted.
- Missing valid input/output addresses from confirmed in-band transactions are
  inserted as unclassified addresses with zero statistics; existing address
  statistics and ownership are untouched.
- One click spends at most 100 address-history pages across all addresses and
  bands. A rate limit or page cap keeps the pages already stored and reports a
  warning; the next click resumes from the cached cursor instead of re-walking
  checked pages. One failing address does not stop the others.
- Once the cached candidates include one at or above the configured minimum
  match score, wider bands are not fetched. Empty windows insert no address.
  The dialog refreshes its candidates only when something was fetched.

## 7. Failures and limits

- A valid-looking uncached txid stays unmatched instead of falling back.
- Manual linking requires a 64-character hexadecimal txid; input is trimmed
  and lowercased before cached lookup, duplicate comparison, and storage, and
  cached lookup is case-insensitive.
- Two equal top scores, or a lead below `0.05`, stay unmatched.
- Missing price, rate, or fee is neutral, never a reject.
- Price deviations above `10 %` and fees outside `0.25..=4.0` reject.
- Pending and CoinJoin candidates need `0.05` above the minimum.
- Wrong checksum, failed status, and non-BTC network are skipped.
- Candidate cap is 5,000; the window is 3× the timestamp tolerance.
- The link dialog shows evidence chips (counterparty, provider, wallet
  destination, change, consolidation, pending, price) and at most 10
  candidates.
- Only `Withdrawal` and `Deposit` rows are linkable.

## 8. Source index

| What | Where |
| --- | --- |
| Minimum, weights, scoring, gates, selection | `src/domain/exchange/matching.rs` |
| Orchestration, import validation, claims | `src/application/exchanges.rs` |
| Gap time-band page walk and cached cursor | `src/application/transactions.rs` |
| Gap window cursor query and transaction cache writes | `src/data/repositories/transactions.rs` |
| Candidate/context loaders | `src/data/repositories/exchanges.rs` |
| Read-only views | `src/data/migrations/0023_reconciliation_views.sql` |
| Persistence | `src/data/repositories/exchanges.rs` (`set_link`, `update_match_states`) |
| Settings | `src/data/repositories/settings.rs`, `src/screens/on_chain_linking.rs` (opened from `src/screens/exchanges.rs`) |
| Picker UI and evidence chips | `src/components/exchanges/link_dialog.rs` |
