#![cfg_attr(not(feature = "server"), allow(dead_code))]
//! On-chain reconciliation scoring for exchange ledger rows.
//!
//! The module is pure: callers provide one exchange ledger row and the cached
//! on-chain transactions, and receive either scored candidates or the result
//! of an automatic match. No database, clock, or network access happens here.
//!
//! # Scoring
//!
//! Each candidate receives a score in `0..=1` for:
//!
//! - an exact hash match;
//! - the best amount match, scaled by how specific that match is;
//! - timestamp proximity;
//! - the flow direction expected for a withdrawal or deposit;
//! - a validated counterparty and its ownership or reuse.
//!
//! Price plausibility and fee plausibility reject a candidate when they are
//! computable and implausible. Pending and CoinJoin candidates need a higher
//! minimum. Change, batch/consolidation, and already-linked state remain
//! evidence flags but no longer add score.
//!
//! An exact hash is definitive and returns a score of `1.0`. All other
//! evidence is combined with the weights in [`OnChainLinkScoringSettings`].
//!
//! # Automatic matching
//!
//! A row is matched automatically in two cases:
//!
//! 1. Its txid exactly matches a cached on-chain txid. Exact hashes may be
//!    shared by several ledger rows because duplicate exports can legitimately
//!    name the same transaction.
//! 2. The unique highest-scoring unclaimed candidate scores at or above
//!    `OnChainLinkScoringSettings::min_match_score` and beats the second
//!    candidate by `AUTO_MATCH_MARGIN`. Pending and CoinJoin candidates need
//!    that margin above the minimum. Exact hashes bypass both.
//!
//! Amount/date matching is one-to-one. A transaction claimed by another row is
//! skipped unless either row is marked as an intentional duplicate. A valid
//! txid that is not cached stays unmatched instead of guessing by amount/date.
use super::{
    ExchangeTransaction, ExchangeTxType, MatchState, OnChainLink, OnChainLinkScoringSettings,
    OnChainLinkSource,
};
use crate::domain::civil_time;
use std::collections::HashSet;
/// Best-score lead over the second candidate required for an automatic match.
const AUTO_MATCH_MARGIN: f64 = 0.05;
const SECONDS_PER_HOUR: f64 = 60.0 * 60.0;
/// Candidates beyond this many timestamp tolerances cannot be an amount/date
/// match, so they do not need to be scored.
const TIMESTAMP_CUTOFF_MULTIPLIER: f64 = 3.0;
/// Minimum amount evidence for the `AmountDate` source label.
const MIN_AMOUNT_EVIDENCE: f64 = 0.5;
/// Minimum timestamp evidence for the `AmountDate` source label.
const MIN_TIMESTAMP_EVIDENCE: f64 = 0.25;
const FLOW_SCORE_FULL: f64 = 1.0;
const FLOW_SCORE_WALLET: f64 = 0.85;
const FLOW_SCORE_EXCHANGE: f64 = 0.6;
const FLOW_SCORE_EXTERNAL: f64 = 0.5;
const COINJOIN_MIN_INPUTS: usize = 5;
const COINJOIN_MIN_OUTPUTS: usize = 5;
const COINJOIN_MIN_EQUAL_OUTPUTS: usize = 3;
/// Extra minimum required from a pending candidate.
const PENDING_MIN_BONUS: f64 = 0.05;
/// Extra minimum required from a CoinJoin candidate.
const COINJOIN_MIN_BONUS: f64 = 0.05;
/// Largest accepted relative fiat-price deviation.
const PRICE_DEVIATION_LIMIT: f64 = 0.10;
const FEE_RATIO_MIN: f64 = 0.25;
const FEE_RATIO_MAX: f64 = 4.0;
const SCORE_SCALE: f64 = 1_000.0;
/// Owner class of one transaction input or output address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressRole {
    LocalWallet,
    LocalExchange,
    External,
}
/// One input of a cached on-chain transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnChainInput {
    /// Value in satoshis. Zero means the previous output value is unknown and
    /// the input is ignored by flow scoring.
    pub value: i64,
    /// Address that owns the spent previous output, when known.
    pub address: Option<String>,
    /// Owner class of the address.
    pub role: AddressRole,
    /// Exchange provider of a local exchange address.
    pub provider_id: Option<i64>,
}
/// One output of a cached on-chain transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnChainOutput {
    /// Value in satoshis.
    pub value: i64,
    /// Address that owns the output, when known.
    pub address: Option<String>,
    /// Mempool script type such as `v0_p2wpkh` or `op_return`.
    pub scriptpubkey_type: String,
    /// Owner class of the address.
    pub role: AddressRole,
    /// Exchange provider of a local exchange address.
    pub provider_id: Option<i64>,
}
/// Cached on-chain transaction prepared for scoring.
#[derive(Debug, Clone, PartialEq)]
pub struct OnChainTransaction {
    pub transaction_id: i64,
    pub txid: String,
    /// Network fee in satoshis.
    pub fee_sats: i64,
    /// Confirmation time as a Unix timestamp in seconds.
    pub block_time: i64,
    /// `block_time`, or the sync time for a pending transaction.
    pub relevant_time: i64,
    /// Whether the transaction is confirmed.
    pub confirmed: bool,
    /// Fee rate in satoshis per virtual byte.
    pub fee_rate_sat_vb: Option<f64>,
    pub input_count: usize,
    pub output_count: usize,
    pub max_equal_outputs: usize,
    pub wallet_received_sats: i64,
    pub wallet_spent_sats: i64,
    pub exchange_received_sats: i64,
    pub exchange_spent_sats: i64,
    pub external_received_sats: i64,
    pub external_spent_sats: i64,
    pub change_address_count: usize,
    pub inputs: Vec<OnChainInput>,
    pub outputs: Vec<OnChainOutput>,
    /// Locally owned addresses that appear in this transaction.
    pub local_addresses: Vec<String>,
}
impl OnChainTransaction {
    /// Net movement across locally owned wallet addresses.
    pub fn known_movement_sats(&self) -> i64 {
        self.wallet_received_sats
            .saturating_sub(self.wallet_spent_sats)
    }
}
/// One scored on-chain candidate.
#[derive(Debug, Clone, PartialEq)]
pub struct OnChainLinkCandidate {
    pub txid: String,
    pub local_addresses: Vec<String>,
    /// Evidence class of the candidate. [`OnChainLinkSource::Manual`] here
    /// means the evidence is too weak for automatic matching; it does not mean
    /// the row was linked manually.
    pub source: OnChainLinkSource,
    /// Rounded confidence in `0..=1`.
    pub likeliness: f64,
    /// Smallest amount difference between the ledger amount and any amount
    /// signal, in satoshis.
    pub amount_delta_sats: Option<i64>,
    /// Absolute distance between the ledger timestamp and the block time.
    pub timestamp_delta_seconds: i64,
    /// Net local movement: received minus spent, in satoshis.
    pub known_movement_sats: i64,
    /// Whether another ledger row already claims this transaction.
    pub is_already_linked: bool,
    /// On-chain network fee in satoshis.
    pub fee_sats: i64,
    /// Confirmation time as a Unix timestamp in seconds.
    pub block_time: i64,
    /// The ledger row's counterparty address, when present.
    pub counterparty_address: Option<String>,
    /// The ledger row's counterparty is an address of this transaction on the
    /// expected side.
    pub counterparty_match: bool,
    /// The counterparty is owned by the account or its provider.
    pub counterparty_owned: bool,
    /// An input or output belongs to the account's provider.
    pub provider_match: bool,
    /// A withdrawal pays one of the local wallet addresses.
    pub wallet_destination: bool,
    /// Every output stays with the same owner (a sweep).
    pub consolidation: bool,
    /// An output returns to an input address.
    pub change: bool,
    /// Whether the candidate is confirmed.
    pub confirmed: bool,
    /// Relative fiat-price error of the ledger row, when known.
    pub price_deviation: Option<f64>,
    /// Actual fee divided by the implied fee, for withdrawals.
    pub fee_ratio: Option<f64>,
    scores: Scores,
}
/// Transactions already claimed by other ledger rows.
///
/// Amount/date auto-matching is one-to-one. A claimed transaction is skipped
/// unless the current row or the row that claimed it is marked as an
/// intentional duplicate. Exact hash matches ignore claims because identical
/// hashes can legitimately describe the same on-chain transaction.
#[derive(Debug, Clone, Default)]
pub struct OnChainClaims {
    claimed: HashSet<String>,
    shareable: HashSet<String>,
}
impl OnChainClaims {
    /// Create an empty claim set.
    pub fn new() -> Self {
        Self::default()
    }
    /// Build claims from a plain txid set. The set cannot carry the duplicate
    /// flag, so every claim is treated as non-shareable.
    pub fn from_linked_txids(linked_txids: &HashSet<String>) -> Self {
        Self {
            claimed: linked_txids.clone(),
            shareable: HashSet::new(),
        }
    }
    /// Record that `txid` is linked to another ledger row. `shareable` is
    /// true when the claiming row is an intentional duplicate.
    pub fn claim(&mut self, txid: impl Into<String>, shareable: bool) {
        let txid = txid.into();
        if shareable {
            self.shareable.insert(txid.clone());
        }
        self.claimed.insert(txid);
    }
    fn blocks(&self, txid: &str, allow_shared: bool) -> bool {
        self.claimed.contains(txid) && !allow_shared && !self.shareable.contains(txid)
    }
}
/// Ledger-side context for one matching pass.
#[derive(Debug, Clone)]
pub struct MatchContext<'a> {
    pub scoring: &'a OnChainLinkScoringSettings,
    pub claims: &'a OnChainClaims,
    /// Provider of the account that owns the ledger row.
    pub provider_id: Option<i64>,
    /// Checksum-validated counterparty address of the ledger row.
    pub counterparty: Option<&'a str>,
    /// How often this account used the counterparty for this transaction type.
    pub counterparty_seen: u32,
    /// Relative fiat-price error of the ledger row, when known.
    pub price_deviation: Option<f64>,
    pub linked_at: i64,
}
/// Result of matching one exchange row against the cached chain data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchResult {
    /// Reconciliation state to persist.
    pub match_state: MatchState,
    /// Cached on-chain txid selected by the match.
    pub matched_tx_id: Option<String>,
    /// Durable link to persist with the row.
    pub on_chain_link: Option<OnChainLink>,
}
impl MatchResult {
    fn unmatched() -> Self {
        Self {
            match_state: MatchState::Unmatched,
            matched_tx_id: None,
            on_chain_link: None,
        }
    }
    fn hash_match(on_chain: &OnChainTransaction, linked_at: i64) -> Self {
        Self {
            match_state: MatchState::HashMatch,
            matched_tx_id: Some(on_chain.txid.clone()),
            on_chain_link: Some(link_from_transaction(
                on_chain,
                OnChainLinkSource::Hash,
                linked_at,
            )),
        }
    }
    fn amount_date_match(candidate: &OnChainLinkCandidate, linked_at: i64) -> Self {
        Self {
            match_state: MatchState::AmountDateMatch,
            matched_tx_id: Some(candidate.txid.clone()),
            on_chain_link: Some(link_from_candidate(
                candidate,
                OnChainLinkSource::AmountDate,
                linked_at,
            )),
        }
    }
}
/// Only withdrawals and deposits can represent a transfer between the
/// exchange and a locally tracked address.
pub fn is_on_chain_linkable(tx_type: ExchangeTxType) -> bool {
    matches!(
        tx_type,
        ExchangeTxType::Withdrawal | ExchangeTxType::Deposit
    )
}
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Scores {
    /// Amount similarity scaled by the match provenance factor.
    amount: f64,
    /// Raw amount similarity for the source label.
    amount_evidence: f64,
    timestamp: f64,
    flow: f64,
    counterparty: f64,
}
/// How specific the value behind the best amount match is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum AmountKind {
    #[default]
    NetMovement,
    Change,
    Aggregate,
    FeeAdjusted,
    SingleOutput,
}
impl AmountKind {
    fn provenance(self) -> f64 {
        match self {
            Self::NetMovement => 0.7,
            Self::Change => 0.75,
            Self::Aggregate => 0.8,
            Self::FeeAdjusted => 0.9,
            Self::SingleOutput => 1.0,
        }
    }
}
#[derive(Debug, Clone, Copy, Default)]
struct AmountScores {
    best_delta: Option<i64>,
    evidence: f64,
    score: f64,
}
fn clamp01(value: f64) -> f64 {
    value.clamp(0.0, 1.0)
}
fn round_score(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    (clamp01(value) * SCORE_SCALE).round() / SCORE_SCALE
}
fn absolute_sats(value: i64) -> i64 {
    i64::try_from(value.unsigned_abs()).unwrap_or(i64::MAX)
}
/// Normalize a user or wire txid: trimmed, lowercase, exactly 64 hex digits.
pub fn normalize_txid(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    looks_like_txid(&value).then_some(value)
}
/// The row's txid when it is a valid uncached-lookup candidate.
pub fn exact_txid(tx: &ExchangeTransaction) -> Option<String> {
    tx.tx_hash.as_deref().and_then(normalize_txid)
}
fn normalized_txid(tx: &ExchangeTransaction) -> Option<String> {
    tx.tx_hash
        .as_deref()
        .map(str::trim)
        .filter(|hash| !hash.is_empty())
        .map(str::to_ascii_lowercase)
}
/// Bitcoin txids are 64 hexadecimal characters. A non-txid value is treated
/// as an internal identifier and may still be matched by amount/date.
fn looks_like_txid(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
fn txid_matches(hash: &str, txid: &str) -> bool {
    txid.eq_ignore_ascii_case(hash)
}
fn timestamp_delta_seconds(tx: &ExchangeTransaction, on_chain: &OnChainTransaction) -> i64 {
    let delta = i128::from(on_chain.block_time) - i128::from(tx.timestamp);
    i64::try_from(delta.unsigned_abs()).unwrap_or(i64::MAX)
}
fn timestamp_tolerance_seconds(scoring: &OnChainLinkScoringSettings) -> f64 {
    scoring.timestamp_tolerance_hours * SECONDS_PER_HOUR
}
fn timestamp_cutoff_seconds(scoring: &OnChainLinkScoringSettings) -> f64 {
    timestamp_tolerance_seconds(scoring) * TIMESTAMP_CUTOFF_MULTIPLIER
}
/// Inclusive time window around one ledger timestamp that can still match.
pub fn candidate_window(timestamp: i64, scoring: &OnChainLinkScoringSettings) -> (i64, i64) {
    let cutoff = timestamp_cutoff_seconds(&scoring.normalized());
    if !cutoff.is_finite() {
        return (timestamp, timestamp);
    }
    let cutoff = cutoff.round() as i64;
    (
        timestamp.saturating_sub(cutoff),
        timestamp.saturating_add(cutoff),
    )
}
/// Ledger fee in satoshis when the fee is denominated in BTC/XBT.
fn ledger_fee_sats(tx: &ExchangeTransaction) -> i64 {
    let is_bitcoin = tx
        .fee_currency
        .as_deref()
        .is_some_and(super::csv::is_bitcoin_currency);
    if !is_bitcoin {
        return 0;
    }
    tx.fee
        .filter(|fee| fee.is_finite())
        .map(|fee| absolute_sats(fee.round() as i64))
        .unwrap_or(0)
}
fn amount_score(delta: i64, tolerance: f64) -> f64 {
    if !tolerance.is_finite() || tolerance <= 0.0 {
        return 0.0;
    }
    1.0 - (delta as f64 / tolerance).min(1.0)
}
fn amount_scores(
    tx: &ExchangeTransaction,
    on_chain: &OnChainTransaction,
    scoring: &OnChainLinkScoringSettings,
) -> AmountScores {
    if !super::csv::is_bitcoin_currency(&tx.currency) {
        return AmountScores::default();
    }
    let exchange_amount = absolute_sats(tx.amount_sats);
    if exchange_amount == 0 {
        return AmountScores::default();
    }
    let tolerance = scoring.amount_tolerance_sats;
    let input_addresses = on_chain
        .inputs
        .iter()
        .filter_map(|input| input.address.as_deref())
        .collect::<HashSet<_>>();
    let mut best_delta: Option<i64> = None;
    let mut best_kind = AmountKind::default();
    let mut best_similarity = 0.0;
    let mut consider = |value: i64, kind: AmountKind| {
        if value < 0 {
            return;
        }
        let delta = i64::try_from((i128::from(value) - i128::from(exchange_amount)).unsigned_abs())
            .unwrap_or(i64::MAX);
        let better =
            best_delta.is_none_or(|best| delta < best || (delta == best && kind > best_kind));
        if better {
            best_delta = Some(delta);
            best_kind = kind;
            best_similarity = amount_score(delta, tolerance);
        }
    };
    consider(
        absolute_sats(on_chain.known_movement_sats()),
        AmountKind::NetMovement,
    );
    for value in [
        on_chain.wallet_received_sats,
        on_chain.wallet_spent_sats,
        on_chain.exchange_received_sats,
        on_chain.exchange_spent_sats,
        on_chain.external_received_sats,
        on_chain.external_spent_sats,
    ] {
        consider(value, AmountKind::Aggregate);
    }
    for output in &on_chain.outputs {
        let direction = match tx.tx_type {
            ExchangeTxType::Withdrawal => output.role != AddressRole::LocalExchange,
            ExchangeTxType::Deposit => output.role != AddressRole::LocalWallet,
            _ => false,
        };
        if direction {
            let kind = if output
                .address
                .as_deref()
                .is_some_and(|address| input_addresses.contains(address))
            {
                AmountKind::Change
            } else {
                AmountKind::SingleOutput
            };
            consider(output.value, kind);
        }
    }
    let fee = ledger_fee_sats(tx);
    match tx.tx_type {
        ExchangeTxType::Withdrawal => {
            let spent_without_change = on_chain
                .exchange_spent_sats
                .saturating_sub(on_chain.exchange_received_sats);
            let destination = if on_chain.external_received_sats > 0 {
                on_chain.external_received_sats
            } else {
                on_chain.wallet_received_sats
            };
            consider(
                spent_without_change.saturating_sub(on_chain.fee_sats),
                AmountKind::FeeAdjusted,
            );
            consider(
                destination.saturating_sub(on_chain.fee_sats),
                AmountKind::FeeAdjusted,
            );
        }
        ExchangeTxType::Deposit => {
            let spent_without_change = on_chain
                .wallet_spent_sats
                .saturating_sub(on_chain.wallet_received_sats)
                .saturating_sub(on_chain.fee_sats);
            consider(
                spent_without_change.saturating_sub(fee),
                AmountKind::FeeAdjusted,
            );
            consider(
                on_chain
                    .external_received_sats
                    .saturating_add(on_chain.exchange_received_sats)
                    .saturating_sub(fee),
                AmountKind::FeeAdjusted,
            );
        }
        _ => {}
    }
    AmountScores {
        best_delta,
        evidence: best_similarity,
        score: best_similarity * best_kind.provenance(),
    }
}
fn same_provider_exchange_spent(on_chain: &OnChainTransaction, provider_id: Option<i64>) -> i64 {
    let Some(provider_id) = provider_id else {
        return 0;
    };
    on_chain
        .inputs
        .iter()
        .filter(|input| {
            input.role == AddressRole::LocalExchange && input.provider_id == Some(provider_id)
        })
        .fold(0_i64, |total, input| total.saturating_add(input.value))
}
fn flow_score(
    tx_type: ExchangeTxType,
    on_chain: &OnChainTransaction,
    provider_id: Option<i64>,
) -> f64 {
    match tx_type {
        ExchangeTxType::Withdrawal if same_provider_exchange_spent(on_chain, provider_id) > 0 => {
            FLOW_SCORE_FULL
        }
        ExchangeTxType::Withdrawal if on_chain.wallet_received_sats > 0 => FLOW_SCORE_WALLET,
        ExchangeTxType::Withdrawal if on_chain.exchange_spent_sats > 0 => FLOW_SCORE_EXCHANGE,
        ExchangeTxType::Withdrawal if on_chain.external_received_sats > 0 => FLOW_SCORE_EXTERNAL,
        ExchangeTxType::Deposit
            if on_chain.wallet_spent_sats > 0 && on_chain.external_received_sats > 0 =>
        {
            FLOW_SCORE_FULL
        }
        ExchangeTxType::Deposit if on_chain.wallet_spent_sats > 0 => FLOW_SCORE_WALLET,
        ExchangeTxType::Deposit
            if on_chain.external_spent_sats > 0 && on_chain.exchange_received_sats > 0 =>
        {
            FLOW_SCORE_EXCHANGE
        }
        _ => 0.0,
    }
}
fn counterparty_matches(
    tx_type: ExchangeTxType,
    on_chain: &OnChainTransaction,
    counterparty: Option<&str>,
) -> bool {
    let Some(counterparty) = counterparty else {
        return false;
    };
    match tx_type {
        ExchangeTxType::Withdrawal => on_chain
            .outputs
            .iter()
            .any(|output| output.address.as_deref() == Some(counterparty)),
        ExchangeTxType::Deposit => on_chain
            .inputs
            .iter()
            .any(|input| input.address.as_deref() == Some(counterparty)),
        _ => false,
    }
}
fn provider_matches(on_chain: &OnChainTransaction, provider_id: Option<i64>) -> bool {
    let Some(provider_id) = provider_id else {
        return false;
    };
    on_chain
        .inputs
        .iter()
        .any(|input| input.provider_id == Some(provider_id))
        || on_chain
            .outputs
            .iter()
            .any(|output| output.provider_id == Some(provider_id))
}
fn wallet_destination(tx_type: ExchangeTxType, on_chain: &OnChainTransaction) -> bool {
    tx_type == ExchangeTxType::Withdrawal
        && on_chain
            .outputs
            .iter()
            .any(|output| output.role == AddressRole::LocalWallet)
}
fn is_consolidation(on_chain: &OnChainTransaction) -> bool {
    on_chain.external_received_sats == 0 && on_chain.wallet_received_sats == 0
}
fn timestamp_scores(
    tx: &ExchangeTransaction,
    on_chain: &OnChainTransaction,
    scoring: &OnChainLinkScoringSettings,
) -> (i64, f64) {
    let delta = timestamp_delta_seconds(tx, on_chain);
    let tolerance = timestamp_tolerance_seconds(scoring);
    if !tolerance.is_finite() || tolerance <= 0.0 {
        return (delta, 0.0);
    }
    if delta as f64 > tolerance * TIMESTAMP_CUTOFF_MULTIPLIER {
        return (delta, 0.0);
    }
    let ratio = delta as f64 / tolerance;
    (delta, (-0.5 * ratio * ratio).exp())
}
fn is_coinjoin(on_chain: &OnChainTransaction) -> bool {
    on_chain.input_count >= COINJOIN_MIN_INPUTS
        && on_chain.output_count >= COINJOIN_MIN_OUTPUTS
        && on_chain.max_equal_outputs >= COINJOIN_MIN_EQUAL_OUTPUTS
}
fn weighted_score(
    has_counterparty: bool,
    scoring: &OnChainLinkScoringSettings,
    scores: Scores,
) -> f64 {
    let mut total = 0.0;
    let mut weight_sum = 0.0;
    let mut add = |weight: f64, score: f64, applicable: bool| {
        if applicable && weight.is_finite() && weight > 0.0 {
            let score = if score.is_finite() {
                score.clamp(0.0, 1.0)
            } else {
                0.0
            };
            total += weight * score;
            weight_sum += weight;
        }
    };
    add(scoring.amount_evidence_weight, scores.amount, true);
    add(scoring.timestamp_proximity_weight, scores.timestamp, true);
    add(scoring.flow_tier_weight, scores.flow, true);
    add(
        scoring.counterparty_tier_weight,
        scores.counterparty,
        has_counterparty,
    );
    if weight_sum.is_finite() && weight_sum > 0.0 {
        total / weight_sum
    } else {
        0.0
    }
}
fn source(scores: Scores) -> OnChainLinkSource {
    if scores.flow > 0.0
        && scores.amount_evidence >= MIN_AMOUNT_EVIDENCE
        && scores.timestamp >= MIN_TIMESTAMP_EVIDENCE
    {
        OnChainLinkSource::AmountDate
    } else {
        OnChainLinkSource::Manual
    }
}
fn counterparty_tier(matched: bool, owned: bool, seen: u32) -> f64 {
    if owned {
        1.0
    } else if matched && seen >= 2 {
        0.95
    } else if matched {
        0.65
    } else {
        0.0
    }
}
fn price_plausible(price_deviation: Option<f64>) -> bool {
    price_deviation.is_none_or(|deviation| deviation.abs() <= PRICE_DEVIATION_LIMIT)
}
fn search_blob(candidate: &OnChainLinkCandidate) -> String {
    let date = civil_time::format_datetime(candidate.block_time);
    format!(
        "{} {} {} {} {} {} {} {} {}",
        candidate.txid,
        date,
        candidate.source.as_str(),
        candidate.likeliness,
        candidate.known_movement_sats,
        candidate.known_movement_sats.unsigned_abs(),
        candidate.fee_sats,
        candidate.amount_delta_sats.unwrap_or_default(),
        candidate.local_addresses.join(" "),
    )
}
fn fee_plausible(ratio: Option<f64>) -> bool {
    ratio.is_none_or(|ratio| ratio.is_finite() && (FEE_RATIO_MIN..=FEE_RATIO_MAX).contains(&ratio))
}
fn counterparty_owned(
    tx_type: ExchangeTxType,
    on_chain: &OnChainTransaction,
    counterparty: Option<&str>,
    provider_id: Option<i64>,
) -> bool {
    let Some(counterparty) = counterparty else {
        return false;
    };
    let owned = |role: AddressRole, provider: Option<i64>| {
        role == AddressRole::LocalWallet
            || (role == AddressRole::LocalExchange && provider == provider_id)
    };
    match tx_type {
        ExchangeTxType::Withdrawal => on_chain.outputs.iter().any(|output| {
            output.address.as_deref() == Some(counterparty)
                && owned(output.role, output.provider_id)
        }),
        ExchangeTxType::Deposit => on_chain.inputs.iter().any(|input| {
            input.address.as_deref() == Some(counterparty) && owned(input.role, input.provider_id)
        }),
        _ => false,
    }
}
fn score_candidate(
    tx: &ExchangeTransaction,
    tx_hash: Option<&str>,
    on_chain: &OnChainTransaction,
    ctx: &MatchContext<'_>,
    is_linked: bool,
) -> OnChainLinkCandidate {
    let exact_hash = tx_hash.is_some_and(|hash| txid_matches(hash, &on_chain.txid));
    let amounts = amount_scores(tx, on_chain, ctx.scoring);
    let (timestamp_delta, timestamp) = timestamp_scores(tx, on_chain, ctx.scoring);
    let flow = flow_score(tx.tx_type, on_chain, ctx.provider_id);
    let counterparty_match = counterparty_matches(tx.tx_type, on_chain, ctx.counterparty);
    let counterparty_owned =
        counterparty_owned(tx.tx_type, on_chain, ctx.counterparty, ctx.provider_id);
    let provider_match = provider_matches(on_chain, ctx.provider_id);
    let wallet_destination = wallet_destination(tx.tx_type, on_chain);
    let consolidation = is_consolidation(on_chain);
    let implied_fee = on_chain
        .exchange_spent_sats
        .saturating_sub(on_chain.exchange_received_sats)
        .saturating_sub(on_chain.external_received_sats)
        .saturating_sub(on_chain.wallet_received_sats);
    let fee_ratio = (tx.tx_type == ExchangeTxType::Withdrawal && implied_fee > 0)
        .then_some(|| on_chain.fee_sats as f64 / implied_fee as f64);
    let scores = Scores {
        amount: amounts.score,
        amount_evidence: amounts.evidence,
        timestamp,
        flow,
        counterparty: if ctx.counterparty.is_some() {
            counterparty_tier(
                counterparty_match,
                counterparty_owned,
                ctx.counterparty_seen,
            )
        } else {
            0.0
        },
    };
    let source = if exact_hash {
        OnChainLinkSource::Hash
    } else {
        source(scores)
    };
    let likeliness = if exact_hash {
        1.0
    } else {
        round_score(weighted_score(
            ctx.counterparty.is_some(),
            ctx.scoring,
            scores,
        ))
    };
    OnChainLinkCandidate {
        txid: on_chain.txid.clone(),
        local_addresses: on_chain.local_addresses.clone(),
        source,
        likeliness,
        amount_delta_sats: amounts.best_delta,
        timestamp_delta_seconds: timestamp_delta,
        known_movement_sats: on_chain.known_movement_sats(),
        is_already_linked: is_linked,
        fee_sats: on_chain.fee_sats,
        block_time: on_chain.block_time,
        counterparty_address: ctx.counterparty.map(str::to_string),
        counterparty_match,
        counterparty_owned,
        provider_match,
        wallet_destination,
        consolidation,
        change: on_chain.change_address_count > 0,
        confirmed: on_chain.confirmed,
        price_deviation: ctx.price_deviation,
        fee_ratio,
        scores,
    }
}
fn sort_candidates(a: &OnChainLinkCandidate, b: &OnChainLinkCandidate) -> std::cmp::Ordering {
    let rank = |source| match source {
        OnChainLinkSource::Hash => 0,
        OnChainLinkSource::AmountDate => 1,
        OnChainLinkSource::Manual => 2,
    };
    rank(a.source)
        .cmp(&rank(b.source))
        .then_with(|| {
            b.likeliness
                .partial_cmp(&a.likeliness)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .then_with(|| a.is_already_linked.cmp(&b.is_already_linked))
        .then_with(|| a.timestamp_delta_seconds.cmp(&b.timestamp_delta_seconds))
        .then_with(|| {
            a.amount_delta_sats
                .unwrap_or(i64::MAX)
                .cmp(&b.amount_delta_sats.unwrap_or(i64::MAX))
        })
        .then_with(|| b.block_time.cmp(&a.block_time))
}
/// Score every cached on-chain transaction and return candidates ordered by
/// likelihood. The search string filters the txid, formatted date, source,
/// likeliness, movement, fee, amount delta, and local addresses.
///
/// Scoring happens before search filtering, so a candidate's confidence does
/// not change while the user narrows the list. `ctx` carries the validated
/// counterparty and provider; policy gates are not applied here.
pub fn candidates(
    tx: &ExchangeTransaction,
    on_chain: &[OnChainTransaction],
    search: &str,
    ctx: &MatchContext<'_>,
    linked_txids: &HashSet<String>,
) -> Vec<OnChainLinkCandidate> {
    if !is_on_chain_linkable(tx.tx_type) {
        return Vec::new();
    }
    let scoring = ctx.scoring.normalized();
    let ctx = MatchContext {
        scoring: &scoring,
        claims: ctx.claims,
        provider_id: ctx.provider_id,
        counterparty: ctx.counterparty,
        counterparty_seen: ctx.counterparty_seen,
        price_deviation: ctx.price_deviation,
        linked_at: ctx.linked_at,
    };
    let tx_hash = normalized_txid(tx);
    let mut values = on_chain
        .iter()
        .map(|candidate| {
            score_candidate(
                tx,
                tx_hash.as_deref(),
                candidate,
                &ctx,
                linked_txids.contains(&candidate.txid),
            )
        })
        .collect::<Vec<_>>();
    if !search.trim().is_empty() {
        let needle = search.trim().to_ascii_lowercase();
        values.retain(|candidate| {
            search_blob(candidate)
                .to_ascii_lowercase()
                .contains(&needle)
        });
    }
    values.sort_by(sort_candidates);
    values
}
fn link_from_transaction(
    on_chain: &OnChainTransaction,
    source: OnChainLinkSource,
    linked_at: i64,
) -> OnChainLink {
    OnChainLink {
        txid: on_chain.txid.clone(),
        local_addresses: on_chain.local_addresses.clone(),
        source,
        linked_at,
    }
}
fn link_from_candidate(
    candidate: &OnChainLinkCandidate,
    source: OnChainLinkSource,
    linked_at: i64,
) -> OnChainLink {
    OnChainLink {
        txid: candidate.txid.clone(),
        local_addresses: candidate.local_addresses.clone(),
        source,
        linked_at,
    }
}
/// Match one exchange row automatically.
///
/// Exact hashes take precedence and may be shared by several rows. Otherwise
/// every unclaimed candidate in the window is scored; an implausible price or
/// fee rejects, pending and CoinJoin candidates need a higher minimum, and the
/// unique highest score above its threshold must beat the second candidate by
/// [`AUTO_MATCH_MARGIN`]. A valid txid that is not in `on_chain` stays
/// unmatched; a non-txid identifier may still fall back to amount/date.
pub fn match_transaction(
    tx: &ExchangeTransaction,
    on_chain: &[OnChainTransaction],
    ctx: &MatchContext<'_>,
) -> MatchResult {
    if !is_on_chain_linkable(tx.tx_type) {
        return MatchResult::unmatched();
    }
    let scoring = ctx.scoring.normalized();
    let ctx = MatchContext {
        scoring: &scoring,
        claims: ctx.claims,
        provider_id: ctx.provider_id,
        counterparty: ctx.counterparty,
        counterparty_seen: ctx.counterparty_seen,
        price_deviation: ctx.price_deviation,
        linked_at: ctx.linked_at,
    };
    let tx_hash = normalized_txid(tx);
    if let Some(hash) = tx_hash.as_deref() {
        if let Some(on_chain_tx) = on_chain
            .iter()
            .find(|candidate| txid_matches(hash, &candidate.txid))
        {
            return MatchResult::hash_match(on_chain_tx, ctx.linked_at);
        }
        if looks_like_txid(hash) {
            return MatchResult::unmatched();
        }
    }
    if !super::csv::is_bitcoin_currency(&tx.currency) || !price_plausible(ctx.price_deviation) {
        return MatchResult::unmatched();
    }
    let allow_shared = tx.is_intentional_duplicate;
    let cutoff = timestamp_cutoff_seconds(&scoring);
    let threshold = if scoring.min_match_score.is_finite() {
        scoring.min_match_score.clamp(0.0, 1.0)
    } else {
        0.9
    };
    let mut scored = Vec::new();
    for on_chain_tx in on_chain {
        if ctx.claims.blocks(&on_chain_tx.txid, allow_shared) {
            continue;
        }
        if timestamp_delta_seconds(tx, on_chain_tx) as f64 > cutoff {
            continue;
        }
        let candidate = score_candidate(tx, tx_hash.as_deref(), on_chain_tx, &ctx, false);
        if !fee_plausible(candidate.fee_ratio) {
            continue;
        }
        let mut candidate_threshold = threshold;
        if !candidate.confirmed {
            candidate_threshold += PENDING_MIN_BONUS;
        }
        if is_coinjoin(on_chain_tx) {
            candidate_threshold += COINJOIN_MIN_BONUS;
        }
        if candidate.likeliness > 0.0 && candidate.likeliness >= candidate_threshold.min(1.0) {
            scored.push(candidate);
        }
    }
    scored.sort_by(|a, b| b.likeliness.total_cmp(&a.likeliness));
    let Some(best) = scored.first() else {
        return MatchResult::unmatched();
    };
    if scored
        .get(1)
        .is_some_and(|second| best.likeliness - second.likeliness < AUTO_MATCH_MARGIN)
    {
        return MatchResult::unmatched();
    }
    MatchResult::amount_date_match(best, ctx.linked_at)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    const ADDRESS: &str = "bc1qtest";
    const EXTERNAL_ADDRESS: &str = "bc1qexternal";
    const BLOCK_TIME: i64 = 1_700_000_000;
    fn role(address: &str) -> AddressRole {
        if address == ADDRESS {
            AddressRole::LocalWallet
        } else {
            AddressRole::External
        }
    }
    fn output(value: i64, address: &str) -> OnChainOutput {
        OnChainOutput {
            value,
            address: Some(address.into()),
            scriptpubkey_type: "v0_p2wpkh".into(),
            role: role(address),
            provider_id: None,
        }
    }
    fn input(value: i64, address: &str) -> OnChainInput {
        OnChainInput {
            value,
            address: Some(address.into()),
            role: role(address),
            provider_id: None,
        }
    }
    fn chain_transaction(
        txid: &str,
        inputs: Vec<OnChainInput>,
        outputs: Vec<OnChainOutput>,
        block_time: i64,
    ) -> OnChainTransaction {
        let mut equal = HashMap::new();
        for output in &outputs {
            *equal.entry(output.value).or_insert(0_usize) += 1;
        }
        let sum_for = |role: AddressRole| {
            outputs
                .iter()
                .filter(|output| output.role == role)
                .fold(0_i64, |total, output| total.saturating_add(output.value))
        };
        let spent_for = |role: AddressRole| {
            inputs
                .iter()
                .filter(|input| input.role == role)
                .fold(0_i64, |total, input| total.saturating_add(input.value))
        };
        let change_address_count = outputs
            .iter()
            .filter(|output| {
                output.address.as_ref().is_some_and(|address| {
                    inputs
                        .iter()
                        .any(|input| input.address.as_ref() == Some(address))
                })
            })
            .count();
        OnChainTransaction {
            transaction_id: 0,
            txid: txid.into(),
            fee_sats: 250,
            block_time,
            relevant_time: block_time,
            confirmed: true,
            fee_rate_sat_vb: None,
            input_count: inputs.len(),
            output_count: outputs.len(),
            max_equal_outputs: equal.values().copied().max().unwrap_or(0),
            wallet_received_sats: sum_for(AddressRole::LocalWallet),
            wallet_spent_sats: spent_for(AddressRole::LocalWallet),
            exchange_received_sats: sum_for(AddressRole::LocalExchange),
            exchange_spent_sats: spent_for(AddressRole::LocalExchange),
            external_received_sats: sum_for(AddressRole::External),
            external_spent_sats: spent_for(AddressRole::External),
            change_address_count,
            inputs,
            outputs,
            local_addresses: vec![ADDRESS.into()],
        }
    }
    fn chain_tx(txid: &str, output_value: i64, input_value: i64) -> OnChainTransaction {
        chain_transaction(
            txid,
            if input_value > 0 {
                vec![input(input_value, EXTERNAL_ADDRESS)]
            } else {
                Vec::new()
            },
            vec![output(output_value, ADDRESS)],
            BLOCK_TIME,
        )
    }
    fn exchange_tx(tx_type: ExchangeTxType, amount_sats: i64) -> ExchangeTransaction {
        ExchangeTransaction {
            id: 1,
            exchange_id: 1,
            fingerprint: "fingerprint".into(),
            timestamp: BLOCK_TIME,
            tx_type,
            amount_sats,
            currency: "BTC".into(),
            fiat_amount: None,
            fiat_currency: None,
            converted_fiat_amount: None,
            converted_fiat_currency: None,
            converted_fee_amount: None,
            converted_fee_currency: None,
            fee: None,
            fee_currency: None,
            tx_hash: None,
            description: None,
            raw_data: Default::default(),
            match_state: MatchState::Unmatched,
            matched_tx_id: None,
            on_chain_link: None,
            is_manually_edited: false,
            is_intentional_duplicate: false,
        }
    }
    fn context<'a>(
        scoring: &'a OnChainLinkScoringSettings,
        claims: &'a OnChainClaims,
    ) -> MatchContext<'a> {
        MatchContext {
            scoring,
            claims,
            provider_id: None,
            counterparty: None,
            counterparty_seen: 0,
            price_deviation: None,
            linked_at: 7,
        }
    }
    fn match_with(tx: &ExchangeTransaction, on_chain: &[OnChainTransaction]) -> MatchResult {
        let scoring = OnChainLinkScoringSettings {
            min_match_score: 0.0,
            ..OnChainLinkScoringSettings::default()
        };
        let claims = OnChainClaims::default();
        match_transaction(tx, on_chain, &context(&scoring, &claims))
    }
    fn match_with_min(
        tx: &ExchangeTransaction,
        on_chain: &[OnChainTransaction],
        min_match_score: f64,
    ) -> MatchResult {
        let scoring = OnChainLinkScoringSettings {
            min_match_score,
            ..OnChainLinkScoringSettings::default()
        };
        let claims = OnChainClaims::default();
        match_transaction(tx, on_chain, &context(&scoring, &claims))
    }
    fn candidate_score(tx: &ExchangeTransaction, on_chain: &OnChainTransaction) -> f64 {
        let scoring = OnChainLinkScoringSettings::default();
        candidate_list(tx, std::slice::from_ref(on_chain), "", &scoring)[0].likeliness
    }
    fn candidate_list(
        tx: &ExchangeTransaction,
        on_chain: &[OnChainTransaction],
        search: &str,
        scoring: &OnChainLinkScoringSettings,
    ) -> Vec<OnChainLinkCandidate> {
        let claims = OnChainClaims::default();
        candidates(
            tx,
            on_chain,
            search,
            &context(scoring, &claims),
            &HashSet::new(),
        )
    }
    fn zero_weight_scoring() -> OnChainLinkScoringSettings {
        OnChainLinkScoringSettings {
            amount_evidence_weight: 0.0,
            timestamp_proximity_weight: 0.0,
            flow_tier_weight: 0.0,
            counterparty_tier_weight: 0.0,
            min_match_score: 0.0,
            ..OnChainLinkScoringSettings::default()
        }
    }
    #[test]
    fn txid_normalization_accepts_only_64_hex() {
        let txid = "a".repeat(64);
        assert_eq!(normalize_txid(&txid), Some(txid.clone()));
        assert_eq!(
            normalize_txid(&format!("  {}  ", txid.to_uppercase())),
            Some(txid.clone()),
        );
        assert_eq!(normalize_txid(""), None);
        assert_eq!(normalize_txid("internal-id"), None);
        assert_eq!(normalize_txid(&"g".repeat(64)), None);

        let mut tx = exchange_tx(ExchangeTxType::Withdrawal, 1);
        assert_eq!(exact_txid(&tx), None);
        tx.tx_hash = Some(txid.clone());
        assert_eq!(exact_txid(&tx), Some(txid));
    }
    #[test]
    fn exact_hash_wins() {
        let chain = chain_tx("match", 100_000, 0);
        let mut tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        tx.tx_hash = Some("match".into());
        let result = match_with(&tx, &[chain]);
        assert_eq!(result.match_state, MatchState::HashMatch);
        assert_eq!(
            result.on_chain_link.unwrap().source,
            OnChainLinkSource::Hash
        );
    }
    #[test]
    fn hash_match_is_case_insensitive() {
        let chain = chain_tx("match", 100_000, 0);
        let mut tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        tx.tx_hash = Some("MATCH".into());
        assert_eq!(match_with(&tx, &[chain]).match_state, MatchState::HashMatch);
    }
    #[test]
    fn exact_hash_may_be_shared_when_claimed() {
        let chain = chain_tx("match", 100_000, 0);
        let mut tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        tx.tx_hash = Some("match".into());
        let mut claims = OnChainClaims::default();
        claims.claim("match", false);
        let scoring = OnChainLinkScoringSettings {
            min_match_score: 0.0,
            ..OnChainLinkScoringSettings::default()
        };
        let result = match_transaction(&tx, &[chain], &context(&scoring, &claims));
        assert_eq!(result.match_state, MatchState::HashMatch);
    }
    #[test]
    fn cached_hash_is_not_replaced_by_amount_date_guess() {
        let mut tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        tx.tx_hash = Some("a".repeat(64));
        let chain = chain_tx("different", 100_000, 0);
        assert_eq!(match_with(&tx, &[chain]).match_state, MatchState::Unmatched);
    }
    #[test]
    fn non_txid_identifier_can_fall_back_to_amount_date() {
        let mut tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        tx.tx_hash = Some("internal-id".into());
        let chain = chain_tx("amount", 100_000, 0);
        assert_eq!(
            match_with(&tx, &[chain]).match_state,
            MatchState::AmountDateMatch
        );
    }
    #[test]
    fn unique_amount_date_candidate_matches() {
        let chain = chain_tx("amount", 100_250, 0);
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        assert_eq!(
            match_with(&tx, &[chain]).match_state,
            MatchState::AmountDateMatch
        );
    }
    #[test]
    fn zero_amount_rows_need_a_low_minimum() {
        let chain = chain_tx("amount", 100_250, 0);
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 0);
        assert_eq!(
            match_with_min(&tx, std::slice::from_ref(&chain), 1.0).match_state,
            MatchState::Unmatched
        );
        assert_eq!(
            match_with_min(&tx, &[chain], 0.0).match_state,
            MatchState::AmountDateMatch
        );
    }
    #[test]
    fn near_tolerance_amount_needs_a_low_minimum() {
        let chain = chain_tx("amount", 104_500, 0);
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let score = candidate_score(&tx, &chain);
        assert_eq!(
            match_with_min(&tx, std::slice::from_ref(&chain), 1.0).match_state,
            MatchState::Unmatched
        );
        assert_eq!(
            match_with_min(&tx, std::slice::from_ref(&chain), score).match_state,
            MatchState::AmountDateMatch,
        );
        assert_eq!(
            match_with_min(&tx, &[chain], score + 0.002).match_state,
            MatchState::Unmatched,
        );
    }
    #[test]
    fn distant_timestamp_needs_a_low_minimum() {
        let chain = chain_transaction(
            "amount",
            Vec::new(),
            vec![output(100_250, ADDRESS)],
            BLOCK_TIME + 12 * 24 * 60 * 60,
        );
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let score = candidate_score(&tx, &chain);
        assert_eq!(
            match_with_min(&tx, std::slice::from_ref(&chain), 1.0).match_state,
            MatchState::Unmatched
        );
        assert_eq!(
            match_with_min(&tx, std::slice::from_ref(&chain), score).match_state,
            MatchState::AmountDateMatch,
        );
        assert_eq!(
            match_with_min(&tx, &[chain], score + 0.002).match_state,
            MatchState::Unmatched,
        );
    }
    #[test]
    fn amount_date_requires_direction_evidence() {
        let chain = chain_transaction(
            "spend",
            vec![input(100_000, ADDRESS)],
            vec![output(100_000, EXTERNAL_ADDRESS)],
            BLOCK_TIME,
        );
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        assert_eq!(
            match_with(&tx, &[chain]).match_state,
            MatchState::AmountDateMatch
        );
    }
    #[test]
    fn fee_adjusted_deposit_matches() {
        let chain = chain_transaction(
            "deposit",
            vec![input(100_250, ADDRESS)],
            vec![output(100_000, EXTERNAL_ADDRESS), output(250, ADDRESS)],
            BLOCK_TIME,
        );
        let tx = exchange_tx(ExchangeTxType::Deposit, 100_000);
        assert_eq!(
            match_with(&tx, &[chain]).match_state,
            MatchState::AmountDateMatch
        );
    }
    #[test]
    fn ambiguous_amount_date_candidates_stay_unmatched() {
        let chain = vec![chain_tx("one", 100_000, 0), chain_tx("two", 100_000, 0)];
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        assert_eq!(match_with(&tx, &chain).match_state, MatchState::Unmatched);
    }
    #[test]
    fn amount_date_respects_claims() {
        let chain = chain_tx("amount", 100_250, 0);
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let mut claims = OnChainClaims::default();
        claims.claim("amount", false);
        let scoring = OnChainLinkScoringSettings {
            min_match_score: 0.0,
            ..OnChainLinkScoringSettings::default()
        };
        let result = match_transaction(&tx, &[chain], &context(&scoring, &claims));
        assert_eq!(result.match_state, MatchState::Unmatched);
    }
    #[test]
    fn amount_date_may_share_a_duplicate_claim() {
        let chain = chain_tx("amount", 100_250, 0);
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let mut claims = OnChainClaims::default();
        claims.claim("amount", true);
        let scoring = OnChainLinkScoringSettings {
            min_match_score: 0.0,
            ..OnChainLinkScoringSettings::default()
        };
        let result = match_transaction(&tx, &[chain], &context(&scoring, &claims));
        assert_eq!(result.match_state, MatchState::AmountDateMatch);
    }
    #[test]
    fn intentional_duplicate_may_share_an_amount_date_match() {
        let chain = chain_tx("amount", 100_250, 0);
        let mut tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        tx.is_intentional_duplicate = true;
        let mut claims = OnChainClaims::default();
        claims.claim("amount", false);
        let scoring = OnChainLinkScoringSettings {
            min_match_score: 0.0,
            ..OnChainLinkScoringSettings::default()
        };
        let result = match_transaction(&tx, &[chain], &context(&scoring, &claims));
        assert_eq!(result.match_state, MatchState::AmountDateMatch);
    }
    #[test]
    fn invalid_settings_never_produce_nan_scores() {
        let scoring = OnChainLinkScoringSettings {
            min_match_score: 0.0,
            amount_evidence_weight: f64::NAN,
            amount_tolerance_sats: 0.0,
            timestamp_tolerance_hours: f64::NAN,
            ..OnChainLinkScoringSettings::default()
        };
        let chain = vec![chain_tx("amount", 100_250, 0)];
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let values = candidate_list(&tx, &chain, "", &scoring);
        assert_eq!(values.len(), 1);
        let candidate = &values[0];
        assert!(candidate.likeliness.is_finite());
        assert!((0.0..=1.0).contains(&candidate.likeliness));
        assert!(candidate.scores.amount.is_finite());
        assert!(candidate.scores.amount_evidence.is_finite());
        assert!(candidate.scores.timestamp.is_finite());
        assert_eq!(
            match_transaction(&tx, &chain, &context(&scoring, &OnChainClaims::default()))
                .match_state,
            MatchState::AmountDateMatch,
        );
    }
    #[test]
    fn zero_weights_disable_amount_date_auto_matching() {
        let chain = chain_tx("amount", 100_250, 0);
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let scoring = zero_weight_scoring();
        let claims = OnChainClaims::default();
        let result = match_transaction(&tx, &[chain], &context(&scoring, &claims));
        assert_eq!(result.match_state, MatchState::Unmatched);
    }
    #[test]
    fn search_filters_candidates_by_txid_and_address() {
        let chain = vec![
            chain_tx("amount", 100_250, 0),
            chain_tx("other", 200_000, 0),
        ];
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let by_txid = candidate_list(
            &tx,
            &chain,
            "AMOUNT",
            &OnChainLinkScoringSettings::default(),
        );
        assert_eq!(by_txid.len(), 1);
        assert_eq!(by_txid[0].txid, "amount");
        let by_address = candidate_list(
            &tx,
            &chain,
            "bc1qtest",
            &OnChainLinkScoringSettings::default(),
        );
        assert_eq!(by_address.len(), 2);
    }
    #[test]
    fn buy_rows_are_not_linkable() {
        let tx = exchange_tx(ExchangeTxType::Buy, 100_000);
        assert!(candidate_list(
            &tx,
            &[chain_tx("one", 100_000, 0)],
            "",
            &OnChainLinkScoringSettings::default(),
        )
        .is_empty(),);
        assert_eq!(
            match_with(&tx, &[chain_tx("one", 100_000, 0)]).match_state,
            MatchState::Unmatched,
        );
    }

    struct MatchCase {
        name: &'static str,
        invariant: &'static str,
        tx: ExchangeTransaction,
        chain: Vec<OnChainTransaction>,
        scoring: OnChainLinkScoringSettings,
        claims: OnChainClaims,
        expected_state: MatchState,
        expected_txid: Option<&'static str>,
        expected_source: Option<OnChainLinkSource>,
        expected_likeliness_permille: Option<u16>,
    }

    fn run_match_case(case: MatchCase) {
        let result =
            match_transaction(&case.tx, &case.chain, &context(&case.scoring, &case.claims));
        assert_eq!(
            result.match_state, case.expected_state,
            "{}",
            case.invariant
        );
        assert_eq!(
            result.matched_tx_id.as_deref(),
            case.expected_txid,
            "{}",
            case.invariant
        );
        assert_eq!(
            result.on_chain_link.as_ref().map(|link| link.source),
            case.expected_source,
            "{}",
            case.invariant
        );
        if let (Some(expected), Some(txid)) =
            (case.expected_likeliness_permille, case.expected_txid)
        {
            let candidates = self::candidate_list(&case.tx, &case.chain, "", &case.scoring);
            let candidate = candidates
                .iter()
                .find(|candidate| candidate.txid == txid)
                .unwrap_or_else(|| panic!("missing candidate for {}", case.name));
            assert_eq!(
                (candidate.likeliness * 1000.0).round() as u16,
                expected,
                "{}",
                case.invariant
            );
        }
    }

    fn base_case(
        name: &'static str,
        invariant: &'static str,
        tx: ExchangeTransaction,
        chain: Vec<OnChainTransaction>,
    ) -> MatchCase {
        MatchCase {
            name,
            invariant,
            tx,
            chain,
            scoring: OnChainLinkScoringSettings {
                min_match_score: 0.0,
                ..OnChainLinkScoringSettings::default()
            },
            claims: OnChainClaims::default(),
            expected_state: MatchState::Unmatched,
            expected_txid: None,
            expected_source: None,
            expected_likeliness_permille: None,
        }
    }

    #[test]
    fn characterization_linkability_matrix() {
        for (tx_type, expected) in [
            (ExchangeTxType::Buy, MatchState::Unmatched),
            (ExchangeTxType::Sell, MatchState::Unmatched),
            (ExchangeTxType::Reward, MatchState::Unmatched),
            (ExchangeTxType::Unknown, MatchState::Unmatched),
            (ExchangeTxType::Withdrawal, MatchState::AmountDateMatch),
            (ExchangeTxType::Deposit, MatchState::AmountDateMatch),
        ] {
            let chain = if tx_type == ExchangeTxType::Deposit {
                chain_transaction(
                    "amount",
                    vec![input(100_000, ADDRESS)],
                    vec![output(100_000, EXTERNAL_ADDRESS)],
                    BLOCK_TIME,
                )
            } else {
                chain_tx("amount", 100_000, 0)
            };
            let tx = exchange_tx(tx_type, 100_000);
            let mut case = base_case(
                "linkability",
                "only withdrawals and deposits are linkable",
                tx,
                vec![chain],
            );
            case.expected_state = expected;
            if expected == MatchState::AmountDateMatch {
                case.expected_txid = Some("amount");
                case.expected_source = Some(OnChainLinkSource::AmountDate);
                case.expected_likeliness_permille = Some(if tx_type == ExchangeTxType::Deposit {
                    1000
                } else {
                    965
                });
            }
            run_match_case(case);
        }
    }

    #[test]
    fn characterization_hash_precedence() {
        let chain = chain_tx("match", 100_000, 0);
        let mut exact = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        exact.tx_hash = Some("match".into());
        let mut case = base_case(
            "hash exact",
            "an exact hash is definitive",
            exact,
            vec![chain.clone()],
        );
        case.expected_state = MatchState::HashMatch;
        case.expected_txid = Some("match");
        case.expected_source = Some(OnChainLinkSource::Hash);
        case.expected_likeliness_permille = Some(1000);
        run_match_case(case);

        let mut upper = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        upper.tx_hash = Some("MATCH".into());
        let mut case = base_case(
            "hash case",
            "txid comparison is case-insensitive",
            upper,
            vec![chain.clone()],
        );
        case.expected_state = MatchState::HashMatch;
        case.expected_txid = Some("match");
        case.expected_source = Some(OnChainLinkSource::Hash);
        run_match_case(case);

        let mut claimed = OnChainClaims::default();
        claimed.claim("match", false);
        let mut shared = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        shared.tx_hash = Some("match".into());
        let mut case = base_case(
            "hash claimed",
            "an exact hash ignores claims",
            shared,
            vec![chain.clone()],
        );
        case.claims = claimed;
        case.expected_state = MatchState::HashMatch;
        case.expected_txid = Some("match");
        case.expected_source = Some(OnChainLinkSource::Hash);
        run_match_case(case);

        let mut uncached = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        uncached.tx_hash = Some("a".repeat(64));
        let case = base_case(
            "hash uncached",
            "a valid-looking uncached txid is not guessed by amount/date",
            uncached,
            vec![chain_tx("amount", 100_000, 0)],
        );
        run_match_case(case);

        let mut internal = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        internal.tx_hash = Some("internal-id".into());
        let mut case = base_case(
            "hash internal",
            "a non-txid identifier falls back to amount/date",
            internal,
            vec![chain_tx("amount", 100_250, 0)],
        );
        case.expected_state = MatchState::AmountDateMatch;
        case.expected_txid = Some("amount");
        case.expected_source = Some(OnChainLinkSource::AmountDate);
        case.expected_likeliness_permille = Some(918);
        run_match_case(case);
    }

    #[test]
    fn characterization_amount_boundaries() {
        for delta in [0_i64, 2_500, 2_501, 5_000] {
            let mut chain = chain_tx("amount", 100_000 + delta, 0);
            chain.fee_sats = 0;
            let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
            let score = candidate_score(&tx, &chain);
            let mut case = base_case(
                "amount boundary",
                "amount evidence scales to zero at the tolerance",
                tx,
                vec![chain],
            );
            case.scoring.min_match_score = 0.0;
            case.expected_state = MatchState::AmountDateMatch;
            case.expected_txid = Some("amount");
            case.expected_source = Some(OnChainLinkSource::AmountDate);
            case.expected_likeliness_permille = Some((score * 1000.0).round() as u16);
            let tx = case.tx.clone();
            let chain = case.chain.clone();
            run_match_case(case);
            assert_eq!(
                match_with_min(&tx, &chain, score).match_state,
                MatchState::AmountDateMatch
            );
            assert_eq!(
                match_with_min(&tx, &chain, score + 0.002).match_state,
                MatchState::Unmatched
            );
        }
        let zero = exchange_tx(ExchangeTxType::Withdrawal, 0);
        let chain = chain_tx("amount", 100_250, 0);
        assert_eq!(
            match_with_min(&zero, std::slice::from_ref(&chain), 1.0).match_state,
            MatchState::Unmatched,
        );
        assert_eq!(
            match_with_min(&zero, &[chain], 0.0).match_state,
            MatchState::AmountDateMatch,
        );
        let mut non_btc = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        non_btc.currency = "USD".into();
        run_match_case(base_case(
            "non btc",
            "non-BTC rows never match",
            non_btc,
            vec![chain_tx("amount", 100_000, 0)],
        ));
    }

    #[test]
    fn characterization_timestamp_boundaries() {
        for (delta, inside) in [
            (0_i64, true),
            (604_800, true),
            (1_000_000, true),
            (1_100_000, true),
            (1_814_400, true),
            (1_814_401, false),
        ] {
            let chain = chain_transaction(
                "time",
                Vec::new(),
                vec![output(100_000, ADDRESS)],
                BLOCK_TIME + delta,
            );
            let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
            let mut case = base_case(
                "timestamp boundary",
                "timestamp evidence decays and cuts off at three tolerances",
                tx,
                vec![chain],
            );
            case.scoring.min_match_score = 0.0;
            if inside {
                let score = candidate_score(&case.tx, &case.chain[0]);
                case.expected_state = MatchState::AmountDateMatch;
                case.expected_txid = Some("time");
                case.expected_source = Some(OnChainLinkSource::AmountDate);
                case.expected_likeliness_permille = Some((score * 1000.0).round() as u16);
                let tx = case.tx.clone();
                let chain = case.chain.clone();
                run_match_case(case);
                assert_eq!(
                    match_with_min(&tx, &chain, score + 0.002).match_state,
                    MatchState::Unmatched,
                );
            } else {
                run_match_case(case);
            }
        }
    }

    #[test]
    fn characterization_direction_evidence() {
        let full = chain_tx("in", 100_000, 0);
        let mut case = base_case(
            "direction full",
            "a withdrawal with net local inflow has full direction evidence",
            exchange_tx(ExchangeTxType::Withdrawal, 100_000),
            vec![full],
        );
        case.expected_state = MatchState::AmountDateMatch;
        case.expected_txid = Some("in");
        case.expected_source = Some(OnChainLinkSource::AmountDate);
        case.expected_likeliness_permille = Some(965);
        run_match_case(case);

        let partial = chain_transaction(
            "partial",
            vec![input(100_000, ADDRESS)],
            vec![output(100_000, ADDRESS)],
            BLOCK_TIME,
        );
        let mut case = base_case(
            "direction partial",
            "zero net movement still keeps partial direction evidence",
            exchange_tx(ExchangeTxType::Withdrawal, 100_000),
            vec![partial],
        );
        case.expected_state = MatchState::AmountDateMatch;
        case.expected_txid = Some("partial");
        case.expected_source = Some(OnChainLinkSource::AmountDate);
        case.expected_likeliness_permille = Some(871);
        run_match_case(case);

        let none = chain_transaction(
            "none",
            vec![input(100_000, ADDRESS)],
            vec![output(100_000, EXTERNAL_ADDRESS)],
            BLOCK_TIME,
        );
        let mut case = base_case(
            "direction external",
            "a withdrawal that pays an external address keeps partial direction evidence",
            exchange_tx(ExchangeTxType::Withdrawal, 100_000),
            vec![none],
        );
        case.expected_state = MatchState::AmountDateMatch;
        case.expected_txid = Some("none");
        case.expected_source = Some(OnChainLinkSource::AmountDate);
        case.expected_likeliness_permille = Some(882);
        run_match_case(case);
    }

    #[test]
    fn characterization_fee_adjustment() {
        let chain = chain_transaction(
            "deposit",
            vec![input(100_250, ADDRESS)],
            vec![output(100_000, EXTERNAL_ADDRESS), output(250, ADDRESS)],
            BLOCK_TIME,
        );
        let mut case = base_case(
            "fee deposit",
            "a deposit amount net of the on-chain fee still matches",
            exchange_tx(ExchangeTxType::Deposit, 100_000),
            vec![chain],
        );
        case.expected_state = MatchState::AmountDateMatch;
        case.expected_txid = Some("deposit");
        case.expected_source = Some(OnChainLinkSource::AmountDate);
        case.expected_likeliness_permille = Some(1000);
        run_match_case(case);
    }

    #[test]
    fn characterization_transaction_shape() {
        let clean = chain_tx("clean", 100_000, 0);
        let mut coinjoin_inputs = Vec::new();
        for _ in 0..5 {
            coinjoin_inputs.push(input(100_000, EXTERNAL_ADDRESS));
        }
        let coinjoin = chain_transaction(
            "coinjoin",
            coinjoin_inputs,
            vec![
                output(100_000, ADDRESS),
                output(100_000, EXTERNAL_ADDRESS),
                output(100_000, EXTERNAL_ADDRESS),
                output(100_000, EXTERNAL_ADDRESS),
                output(100_000, EXTERNAL_ADDRESS),
            ],
            BLOCK_TIME,
        );
        let mut batch_outputs = Vec::new();
        for _ in 0..10 {
            batch_outputs.push(output(10_000, EXTERNAL_ADDRESS));
        }
        let batch = chain_transaction("batch", Vec::new(), batch_outputs, BLOCK_TIME);

        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        assert!(is_coinjoin(&coinjoin));
        let clean_score = candidate_score(&tx, &clean);
        let coinjoin_score = candidate_score(&tx, &coinjoin);
        assert_eq!(
            coinjoin_score, clean_score,
            "shape is no longer a score term",
        );
        assert_eq!(
            match_with_min(&tx, std::slice::from_ref(&coinjoin), coinjoin_score).match_state,
            MatchState::Unmatched,
            "CoinJoin needs 0.05 above the minimum",
        );
        assert_eq!(
            match_with_min(&tx, std::slice::from_ref(&coinjoin), coinjoin_score - 0.06).match_state,
            MatchState::AmountDateMatch,
        );
        assert_eq!(
            match_with(&tx, &[batch]).match_state,
            MatchState::AmountDateMatch,
            "batch and consolidation remain badges",
        );
    }

    #[test]
    fn characterization_claims() {
        let chain = chain_tx("amount", 100_250, 0);
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let mut blocked = OnChainClaims::default();
        blocked.claim("amount", false);
        let mut case = base_case(
            "claim blocked",
            "a non-shareable claim blocks amount/date matching",
            tx.clone(),
            vec![chain.clone()],
        );
        case.claims = blocked;
        run_match_case(case);

        let mut shared = OnChainClaims::default();
        shared.claim("amount", true);
        let mut case = base_case(
            "claim shared",
            "a shareable claim allows amount/date matching",
            tx.clone(),
            vec![chain.clone()],
        );
        case.claims = shared;
        case.expected_state = MatchState::AmountDateMatch;
        case.expected_txid = Some("amount");
        case.expected_source = Some(OnChainLinkSource::AmountDate);
        case.expected_likeliness_permille = Some(918);
        run_match_case(case);

        let mut duplicate = tx.clone();
        duplicate.is_intentional_duplicate = true;
        let mut claims = OnChainClaims::default();
        claims.claim("amount", false);
        let mut case = base_case(
            "current duplicate",
            "the current intentional duplicate may share a claim",
            duplicate,
            vec![chain],
        );
        case.claims = claims;
        case.expected_state = MatchState::AmountDateMatch;
        case.expected_txid = Some("amount");
        case.expected_source = Some(OnChainLinkSource::AmountDate);
        case.expected_likeliness_permille = Some(918);
        run_match_case(case);
    }

    #[test]
    fn characterization_ambiguity() {
        let chain = vec![chain_tx("one", 100_000, 0), chain_tx("two", 100_000, 0)];
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let mut case = base_case(
            "ambiguous",
            "two equally strong candidates stay unmatched",
            tx,
            chain,
        );
        case.expected_state = MatchState::Unmatched;
        run_match_case(case);

        let one = vec![chain_tx("one", 100_000, 0)];
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        assert_eq!(
            match_with_min(&tx, &one, 0.9).match_state,
            MatchState::AmountDateMatch,
        );
    }

    #[test]
    fn characterization_settings_validation() {
        let chain = vec![chain_tx("amount", 100_250, 0)];
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let mut zero = base_case(
            "zero weights",
            "zero weights disable automatic matching",
            tx.clone(),
            chain.clone(),
        );
        zero.scoring = zero_weight_scoring();
        run_match_case(zero);

        let mut invalid = base_case(
            "invalid settings",
            "non-finite settings still produce finite scores",
            tx.clone(),
            chain.clone(),
        );
        invalid.scoring = OnChainLinkScoringSettings {
            min_match_score: 0.0,
            amount_evidence_weight: f64::NAN,
            amount_tolerance_sats: 0.0,
            timestamp_tolerance_hours: f64::NAN,
            ..OnChainLinkScoringSettings::default()
        };
        invalid.expected_state = MatchState::AmountDateMatch;
        invalid.expected_txid = Some("amount");
        invalid.expected_source = Some(OnChainLinkSource::AmountDate);
        invalid.expected_likeliness_permille = Some(933);
        run_match_case(invalid);

        let mut negative = base_case(
            "negative settings",
            "negative weights normalize to zero",
            tx,
            chain,
        );
        negative.scoring = OnChainLinkScoringSettings {
            min_match_score: 0.0,
            amount_evidence_weight: -1.0,
            ..OnChainLinkScoringSettings::default()
        };
        negative.expected_state = MatchState::AmountDateMatch;
        negative.expected_txid = Some("amount");
        negative.expected_source = Some(OnChainLinkSource::AmountDate);
        negative.expected_likeliness_permille = Some(933);
        run_match_case(negative);
    }

    #[test]
    fn characterization_candidate_order_and_search() {
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let chain = vec![
            chain_tx("medium", 102_000, 0),
            chain_tx("best", 100_000, 0),
            chain_tx("worst", 104_000, 0),
        ];
        let ordered = self::candidate_list(&tx, &chain, "", &OnChainLinkScoringSettings::default());
        let txids: Vec<&str> = ordered
            .iter()
            .map(|candidate| candidate.txid.as_str())
            .collect();
        assert_eq!(txids, ["best", "medium", "worst"]);

        let filtered =
            self::candidate_list(&tx, &chain, "WORST", &OnChainLinkScoringSettings::default());
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].txid, "worst");
        assert!(
            (filtered[0].likeliness - ordered[2].likeliness).abs() < f64::EPSILON,
            "search must not change likeliness"
        );
    }
    #[test]
    fn characterization_counterparty_policy() {
        let tolerance = 604_800_i64;
        let external_chain = |delta: i64| {
            chain_transaction(
                "withdrawal",
                Vec::new(),
                vec![output(100_000, EXTERNAL_ADDRESS)],
                BLOCK_TIME + delta,
            )
        };
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let scoring = OnChainLinkScoringSettings {
            min_match_score: 0.0,
            ..OnChainLinkScoringSettings::default()
        };
        let claims = OnChainClaims::default();
        let ctx = MatchContext {
            scoring: &scoring,
            claims: &claims,
            provider_id: None,
            counterparty: Some(EXTERNAL_ADDRESS),
            counterparty_seen: 0,
            price_deviation: None,
            linked_at: 7,
        };
        let score = |chain: &OnChainTransaction, ctx: &MatchContext<'_>| {
            candidates(&tx, std::slice::from_ref(chain), "", ctx, &HashSet::new())[0].likeliness
        };

        let unfamiliar = external_chain(tolerance * 3 / 2);
        let unfamiliar_score = score(&unfamiliar, &ctx);
        assert_eq!(
            match_transaction(&tx, &[unfamiliar], &ctx).match_state,
            MatchState::AmountDateMatch,
            "the minimum is the only gate",
        );

        let familiar = external_chain(tolerance * 3 / 2);
        let familiar_ctx = MatchContext {
            counterparty_seen: 2,
            ..ctx
        };
        assert!(
            score(&familiar, &familiar_ctx) > unfamiliar_score,
            "a reused counterparty scores higher",
        );

        let close = external_chain(tolerance * 2 / 5);
        assert!(
            score(&close, &ctx) > unfamiliar_score,
            "a close timestamp scores higher than a distant one",
        );

        let mismatch = chain_transaction(
            "mismatch",
            Vec::new(),
            vec![output(100_000, "bc1qothercounterparty")],
            BLOCK_TIME + tolerance * 3 / 2,
        );
        assert!(
            score(&mismatch, &ctx) < score(&close, &ctx),
            "a candidate without the counterparty scores lower",
        );

        let deposit_chain = chain_transaction(
            "deposit",
            vec![input(100_000, ADDRESS)],
            vec![output(100_000, EXTERNAL_ADDRESS)],
            BLOCK_TIME + tolerance * 3 / 2,
        );
        let deposit = exchange_tx(ExchangeTxType::Deposit, 100_000);
        let owned_ctx = MatchContext {
            counterparty: Some(ADDRESS),
            ..ctx
        };
        let score_deposit = |chain: &OnChainTransaction, ctx: &MatchContext<'_>| {
            candidates(
                &deposit,
                std::slice::from_ref(chain),
                "",
                ctx,
                &HashSet::new(),
            )[0]
            .likeliness
        };
        assert!(
            score_deposit(&deposit_chain, &owned_ctx) > score_deposit(&deposit_chain, &ctx),
            "an owned counterparty scores higher",
        );
        assert_eq!(
            match_transaction(&deposit, std::slice::from_ref(&deposit_chain), &owned_ctx)
                .match_state,
            MatchState::AmountDateMatch,
        );

        let strict = OnChainLinkScoringSettings {
            min_match_score: 1.0,
            ..OnChainLinkScoringSettings::default()
        };
        let strict_ctx = MatchContext {
            scoring: &strict,
            ..owned_ctx
        };
        let perfect_deposit = chain_transaction(
            "perfect",
            vec![input(100_000, ADDRESS)],
            vec![output(100_000, EXTERNAL_ADDRESS)],
            BLOCK_TIME,
        );
        assert_eq!(
            match_transaction(
                &deposit,
                std::slice::from_ref(&perfect_deposit),
                &strict_ctx
            )
            .match_state,
            MatchState::AmountDateMatch,
            "a perfect score passes the default maximum",
        );
    }

    #[test]
    fn characterization_consolidation_flow() {
        let mut exchange_input = input(300_000, EXTERNAL_ADDRESS);
        exchange_input.role = AddressRole::LocalExchange;
        exchange_input.provider_id = Some(1);
        let mut change = output(100_000, EXTERNAL_ADDRESS);
        change.role = AddressRole::LocalExchange;
        change.provider_id = Some(1);
        let consolidation =
            chain_transaction("sweep", vec![exchange_input], vec![change], BLOCK_TIME);
        let normal = chain_tx("normal", 100_000, 0);
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let scoring = OnChainLinkScoringSettings {
            min_match_score: 0.0,
            ..OnChainLinkScoringSettings::default()
        };
        let claims = OnChainClaims::default();
        let ctx = MatchContext {
            scoring: &scoring,
            claims: &claims,
            provider_id: Some(1),
            counterparty: None,
            counterparty_seen: 0,
            price_deviation: None,
            linked_at: 7,
        };
        let sweep = candidates(&tx, &[consolidation], "", &ctx, &HashSet::new());
        let plain = candidates(&tx, &[normal], "", &ctx, &HashSet::new());
        assert!(sweep[0].consolidation);
        assert!(sweep[0].likeliness < plain[0].likeliness);
    }
    #[test]
    fn characterization_policy_gates_and_badges() {
        let scoring = OnChainLinkScoringSettings {
            min_match_score: 0.0,
            ..OnChainLinkScoringSettings::default()
        };
        let claims = OnChainClaims::default();
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let mut provider_input = input(100_250, EXTERNAL_ADDRESS);
        provider_input.role = AddressRole::LocalExchange;
        provider_input.provider_id = Some(1);
        let fee_chain = chain_transaction(
            "fee",
            vec![provider_input],
            vec![output(100_000, ADDRESS)],
            BLOCK_TIME,
        );
        let ctx = MatchContext {
            scoring: &scoring,
            claims: &claims,
            provider_id: Some(1),
            counterparty: None,
            counterparty_seen: 0,
            price_deviation: None,
            linked_at: 7,
        };

        let near = chain_transaction("near", vec![], vec![output(99_850, ADDRESS)], BLOCK_TIME);
        let confirmed = candidates(&tx, std::slice::from_ref(&near), "", &ctx, &HashSet::new());
        let mut pending = near.clone();
        pending.confirmed = false;
        let pending_candidate = candidates(
            &tx,
            std::slice::from_ref(&pending),
            "",
            &ctx,
            &HashSet::new(),
        );
        assert_eq!(
            pending_candidate[0].likeliness, confirmed[0].likeliness,
            "pending is a gate, not a score term",
        );
        assert_eq!(
            match_with_min(&tx, std::slice::from_ref(&near), 0.945).match_state,
            MatchState::AmountDateMatch,
        );
        assert_eq!(
            match_with_min(&tx, &[pending], 0.945).match_state,
            MatchState::Unmatched,
            "a pending candidate needs 0.05 more",
        );

        let clean = chain_tx("clean", 100_000, 0);
        let priced_ctx = MatchContext {
            price_deviation: Some(0.11),
            ..ctx
        };
        assert_eq!(
            match_transaction(&tx, std::slice::from_ref(&clean), &priced_ctx).match_state,
            MatchState::Unmatched,
            "an implausible price rejects",
        );
        assert_eq!(
            candidates(
                &tx,
                std::slice::from_ref(&clean),
                "",
                &priced_ctx,
                &HashSet::new()
            )
            .len(),
            1,
            "the picker still shows the rejected candidate",
        );
        let at_limit = MatchContext {
            price_deviation: Some(0.10),
            ..ctx
        };
        assert_eq!(
            match_transaction(&tx, std::slice::from_ref(&clean), &at_limit).match_state,
            MatchState::AmountDateMatch,
            "the price limit is inclusive",
        );

        assert_eq!(
            match_transaction(&tx, std::slice::from_ref(&fee_chain), &ctx).match_state,
            MatchState::AmountDateMatch,
            "a plausible fee passes",
        );
        let mut bad_fee = fee_chain.clone();
        bad_fee.fee_sats = 10_000;
        assert_eq!(
            match_transaction(&tx, std::slice::from_ref(&bad_fee), &ctx).match_state,
            MatchState::Unmatched,
            "an impossible fee rejects",
        );
        for (fee, expected) in [
            (62_i64, MatchState::Unmatched),
            (63, MatchState::AmountDateMatch),
            (1_000, MatchState::AmountDateMatch),
            (1_001, MatchState::Unmatched),
        ] {
            let mut boundary = fee_chain.clone();
            boundary.fee_sats = fee;
            assert_eq!(
                match_transaction(&tx, std::slice::from_ref(&boundary), &ctx).match_state,
                expected,
                "fee ratio boundary {fee}",
            );
        }
        let no_implied_fee = MatchContext {
            provider_id: None,
            ..ctx
        };
        assert_eq!(
            match_transaction(&tx, std::slice::from_ref(&clean), &no_implied_fee).match_state,
            MatchState::AmountDateMatch,
            "an uncomputable fee is neutral",
        );

        let without = candidates(&tx, std::slice::from_ref(&clean), "", &ctx, &HashSet::new());
        let mut changed = clean.clone();
        changed.change_address_count = 1;
        let with_change = candidates(
            &tx,
            std::slice::from_ref(&changed),
            "",
            &ctx,
            &HashSet::new(),
        );
        assert!(with_change[0].change);
        assert_eq!(
            with_change[0].likeliness, without[0].likeliness,
            "change is a badge, not a score term",
        );
    }

    #[test]
    fn perfect_non_txid_candidate_reaches_full_score() {
        let mut provider_input = input(100_250, EXTERNAL_ADDRESS);
        provider_input.role = AddressRole::LocalExchange;
        provider_input.provider_id = Some(1);
        let chain = chain_transaction(
            "perfect",
            vec![provider_input],
            vec![output(100_000, ADDRESS), output(250, EXTERNAL_ADDRESS)],
            BLOCK_TIME,
        );
        let mut tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        tx.tx_hash = Some("internal-id".into());
        let scoring = OnChainLinkScoringSettings::default();
        let claims = OnChainClaims::default();
        let ctx = MatchContext {
            scoring: &scoring,
            claims: &claims,
            provider_id: Some(1),
            counterparty: None,
            counterparty_seen: 0,
            price_deviation: None,
            linked_at: 7,
        };
        let scored = candidates(&tx, std::slice::from_ref(&chain), "", &ctx, &HashSet::new());
        assert_eq!(scored[0].likeliness, 1.0);
        let mut strict = scoring.clone();
        strict.min_match_score = 0.9;
        let strict_ctx = MatchContext {
            scoring: &strict,
            ..ctx
        };
        assert_eq!(
            match_transaction(&tx, std::slice::from_ref(&chain), &strict_ctx).match_state,
            MatchState::AmountDateMatch,
        );
    }
    #[test]
    fn amount_provenance_orders_specificity() {
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let scoring = OnChainLinkScoringSettings::default();
        let score = |chain: &OnChainTransaction| {
            candidate_list(&tx, std::slice::from_ref(chain), "", &scoring)[0]
                .scores
                .amount
        };
        let single = chain_tx("single", 100_000, 0);
        let mut aggregate_input = input(100_000, EXTERNAL_ADDRESS);
        aggregate_input.role = AddressRole::LocalExchange;
        let mut aggregate = chain_transaction(
            "aggregate",
            vec![aggregate_input],
            vec![
                output(50_000, EXTERNAL_ADDRESS),
                output(50_000, "bc1qother"),
            ],
            BLOCK_TIME,
        );
        aggregate.fee_sats = 10_000;
        let fee_adjusted = chain_transaction(
            "fee",
            vec![],
            vec![output(101_000, EXTERNAL_ADDRESS)],
            BLOCK_TIME,
        );
        let mut fee_adjusted = fee_adjusted;
        fee_adjusted.fee_sats = 1_000;
        let change = chain_transaction(
            "change",
            vec![input(60_000, "bc1qinput"), input(50_000, "bc1qother")],
            vec![output(100_000, "bc1qinput"), output(5_000, "bc1qother")],
            BLOCK_TIME,
        );
        assert_eq!(score(&single), 1.0);
        assert_eq!(score(&fee_adjusted), 0.9);
        assert_eq!(score(&aggregate), 0.8);
        assert_eq!(score(&change), 0.75);
    }
    #[test]
    fn best_candidate_needs_a_five_point_lead() {
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let close = vec![chain_tx("best", 100_000, 0), chain_tx("close", 100_250, 0)];
        assert_eq!(
            match_with_min(&tx, &close, 0.85).match_state,
            MatchState::Unmatched,
            "a 0.024 lead is not enough",
        );
        let far = vec![chain_tx("best", 100_000, 0), chain_tx("far", 100_700, 0)];
        let result = match_with_min(&tx, &far, 0.85);
        assert_eq!(result.match_state, MatchState::AmountDateMatch);
        assert_eq!(result.matched_tx_id.as_deref(), Some("best"));

        let below = vec![chain_tx("best", 100_000, 0), chain_tx("below", 100_250, 0)];
        assert_eq!(
            match_with_min(&tx, &below, 0.95).match_state,
            MatchState::AmountDateMatch,
            "a second candidate below its threshold does not block",
        );
    }
    #[test]
    fn minimum_bonuses_clamp_at_one() {
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let mut pending_input = input(100_250, EXTERNAL_ADDRESS);
        pending_input.role = AddressRole::LocalExchange;
        pending_input.provider_id = Some(1);
        let mut pending = chain_transaction(
            "pending",
            vec![pending_input],
            vec![output(100_000, ADDRESS)],
            BLOCK_TIME,
        );
        pending.confirmed = false;

        let mut provider_input = input(100_000, EXTERNAL_ADDRESS);
        provider_input.role = AddressRole::LocalExchange;
        provider_input.provider_id = Some(1);
        let coinjoin = chain_transaction(
            "coinjoin",
            vec![
                provider_input.clone(),
                input(10_000, EXTERNAL_ADDRESS),
                input(10_000, "bc1qa"),
                input(10_000, "bc1qb"),
                input(10_000, "bc1qc"),
            ],
            vec![
                output(100_000, ADDRESS),
                output(10_000, EXTERNAL_ADDRESS),
                output(10_000, "bc1qa"),
                output(10_000, "bc1qb"),
                output(10_000, "bc1qc"),
            ],
            BLOCK_TIME,
        );
        let scoring = OnChainLinkScoringSettings {
            min_match_score: 1.0,
            ..OnChainLinkScoringSettings::default()
        };
        let claims = OnChainClaims::default();
        let ctx = MatchContext {
            scoring: &scoring,
            claims: &claims,
            provider_id: Some(1),
            counterparty: None,
            counterparty_seen: 0,
            price_deviation: None,
            linked_at: 7,
        };
        assert_eq!(
            match_transaction(&tx, std::slice::from_ref(&pending), &ctx).match_state,
            MatchState::AmountDateMatch,
            "the pending bonus clamps at 1.0",
        );
        assert_eq!(
            match_transaction(&tx, std::slice::from_ref(&coinjoin), &ctx).match_state,
            MatchState::AmountDateMatch,
            "the CoinJoin bonus clamps at 1.0",
        );
    }
    #[test]
    fn picker_lists_an_exact_hash_first() {
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let mut hashed = tx.clone();
        hashed.tx_hash = Some("match".into());
        let chain = vec![chain_tx("other", 100_000, 0), chain_tx("match", 300_000, 0)];
        let values = candidate_list(&hashed, &chain, "", &OnChainLinkScoringSettings::default());
        assert_eq!(values[0].txid, "match");
        assert_eq!(values[0].likeliness, 1.0);
        assert_eq!(values[0].source, OnChainLinkSource::Hash);
    }

    #[test]
    fn minimum_score_is_inclusive() {
        let chain = chain_tx("amount", 100_000, 0);
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let score = candidate_score(&tx, &chain);
        assert_eq!(
            match_with_min(&tx, &[chain], score).match_state,
            MatchState::AmountDateMatch,
        );
    }

    #[test]
    fn below_the_minimum_stays_unmatched() {
        let chain = chain_tx("amount", 100_000, 0);
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let score = candidate_score(&tx, &chain);
        assert_eq!(
            match_with_min(&tx, &[chain], score + 0.01).match_state,
            MatchState::Unmatched,
        );
    }

    #[test]
    fn the_highest_of_two_candidates_wins() {
        let chain = vec![chain_tx("worse", 102_000, 0), chain_tx("best", 100_000, 0)];
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let result = match_with_min(&tx, &chain, 0.0);
        assert_eq!(result.match_state, MatchState::AmountDateMatch);
        assert_eq!(result.matched_tx_id.as_deref(), Some("best"));
    }

    #[test]
    fn equal_top_scores_stay_unmatched_at_zero() {
        let chain = vec![chain_tx("one", 100_000, 0), chain_tx("two", 100_000, 0)];
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        assert_eq!(
            match_with_min(&tx, &chain, 0.0).match_state,
            MatchState::Unmatched,
        );
    }

    #[test]
    fn a_lower_tie_does_not_block_a_unique_top() {
        let chain = vec![
            chain_tx("best", 100_000, 0),
            chain_tx("low-one", 102_000, 0),
            chain_tx("low-two", 102_000, 0),
        ];
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let result = match_with_min(&tx, &chain, 0.0);
        assert_eq!(result.match_state, MatchState::AmountDateMatch);
        assert_eq!(result.matched_tx_id.as_deref(), Some("best"));
    }

    #[test]
    fn a_weak_direction_candidate_needs_a_low_minimum() {
        let mut spent = input(100_000, EXTERNAL_ADDRESS);
        spent.role = AddressRole::LocalExchange;
        let chain = chain_transaction(
            "weak",
            vec![spent],
            vec![output(100_000, EXTERNAL_ADDRESS)],
            BLOCK_TIME,
        );
        let tx = exchange_tx(ExchangeTxType::Withdrawal, 100_000);
        let score = candidate_score(&tx, &chain);
        assert_eq!(
            match_with_min(&tx, std::slice::from_ref(&chain), score).match_state,
            MatchState::AmountDateMatch,
        );
        assert_eq!(
            match_with_min(&tx, &[chain], 1.0).match_state,
            MatchState::Unmatched,
        );
    }
}
