#![allow(clippy::should_implement_trait)]
#![cfg_attr(not(feature = "server"), allow(dead_code))]
//! Exchange ledger domain: accounts, imported transaction rows, CSV column
//! mappings, table queries, and on-chain reconciliation value types.
//!
//! The exchange ledger is independent from the on-chain transaction store.
//! Amounts are normalised to satoshis because only BTC/XBT rows are imported.
pub mod csv;
pub mod matching;
use crate::domain::table::{TablePage, TableQuery};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
/// Kind of one exchange ledger row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExchangeTxType {
    Buy,
    Sell,
    Reward,
    Withdrawal,
    Deposit,
    Unknown,
}
impl ExchangeTxType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Buy => "buy",
            Self::Sell => "sell",
            Self::Reward => "reward",
            Self::Withdrawal => "withdrawal",
            Self::Deposit => "deposit",
            Self::Unknown => "unknown",
        }
    }
    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "buy" => Some(Self::Buy),
            "sell" => Some(Self::Sell),
            "reward" => Some(Self::Reward),
            "withdrawal" => Some(Self::Withdrawal),
            "deposit" => Some(Self::Deposit),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }
}
/// Reconciliation state of one exchange ledger row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchState {
    HashMatch,
    AmountDateMatch,
    ManualMatch,
    Unmatched,
}
impl MatchState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HashMatch => "hash_match",
            Self::AmountDateMatch => "amount_date_match",
            Self::ManualMatch => "manual_match",
            Self::Unmatched => "unmatched",
        }
    }
    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "hash_match" => Some(Self::HashMatch),
            "amount_date_match" => Some(Self::AmountDateMatch),
            "manual_match" => Some(Self::ManualMatch),
            "unmatched" => Some(Self::Unmatched),
            _ => None,
        }
    }
}
/// Evidence source of a durable on-chain link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnChainLinkSource {
    Hash,
    AmountDate,
    Manual,
}
impl OnChainLinkSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hash => "hash",
            Self::AmountDate => "amount_date",
            Self::Manual => "manual",
        }
    }
    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "hash" => Some(Self::Hash),
            "amount_date" => Some(Self::AmountDate),
            "manual" => Some(Self::Manual),
            _ => None,
        }
    }
}
/// Durable link between an exchange ledger row and cached on-chain data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnChainLink {
    pub txid: String,
    pub local_addresses: Vec<String>,
    pub source: OnChainLinkSource,
    pub linked_at: i64,
}
/// One exchange account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExchangeAccount {
    pub id: i64,
    pub name: String,
    /// `None` means Manual Import: the ledger was imported without a
    /// matching exchange provider and does not contribute to an address
    /// balance.
    pub provider_id: Option<i64>,
    pub provider_name: Option<String>,
    pub created_at: i64,
    pub last_imported_at: Option<i64>,
    pub last_modified_at: i64,
}
/// Duplicate ledger row shown by the resolution dialog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExchangeDuplicateInfo {
    pub transaction_id: i64,
    pub tx_type: ExchangeTxType,
    pub amount_sats: i64,
    pub currency: String,
    pub timestamp: i64,
    pub tx_hash: Option<String>,
    pub description: Option<String>,
}
/// One exchange transaction together with its derived fiat conversion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExchangeTransaction {
    pub id: i64,
    pub exchange_id: i64,
    pub fingerprint: String,
    pub timestamp: i64,
    pub tx_type: ExchangeTxType,
    pub amount_sats: i64,
    pub currency: String,
    pub fiat_amount: Option<f64>,
    pub fiat_currency: Option<String>,
    /// Derived at read time from the original fiat value and the current
    /// default currency. Never stored.
    pub converted_fiat_amount: Option<f64>,
    pub converted_fiat_currency: Option<String>,
    /// Derived at read time from a fiat-denominated fee and the current
    /// default currency. Never stored; BTC/XBT fees keep their BTC amount.
    pub converted_fee_amount: Option<f64>,
    pub converted_fee_currency: Option<String>,
    /// Fee amount in storage units: satoshis when `fee_currency` is BTC/XBT,
    /// the fee currency's own units otherwise.
    pub fee: Option<f64>,
    pub fee_currency: Option<String>,
    pub tx_hash: Option<String>,
    pub description: Option<String>,
    pub raw_data: BTreeMap<String, String>,
    pub match_state: MatchState,
    pub matched_tx_id: Option<String>,
    pub on_chain_link: Option<OnChainLink>,
    pub is_manually_edited: bool,
    pub is_intentional_duplicate: bool,
}
/// One row of the exchanges list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExchangeAccountRow {
    pub id: i64,
    pub name: String,
    /// `None` means Manual Import.
    pub provider_id: Option<i64>,
    pub provider_name: Option<String>,
    /// Optional brand color of the provider, shown beside its name.
    pub provider_color: Option<String>,
    /// All ledger rows of the account.
    pub tx_count: i64,
    /// Withdrawals/deposits with a non-unmatched reconciliation state.
    pub onchain_matched_count: i64,
    /// All withdrawals/deposits, whether matched or not.
    pub onchain_total_count: i64,
    pub first_tx_time: Option<i64>,
    pub last_tx_time: Option<i64>,
    pub last_modified_at: i64,
}
/// One exchange KPI: the BTC amount, its default-currency value, and the
/// number of ledger entries that contributed to it.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct ExchangeKpiMetric {
    pub sats: i64,
    pub fiat: f64,
    pub count: i64,
}
/// Ledger fields needed to value exchange KPIs. The full transaction rows are
/// only loaded for the tables; keeping this projection small avoids carrying
/// raw CSV data through the KPI calculation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExchangeKpiTransaction {
    pub timestamp: i64,
    pub tx_type: ExchangeTxType,
    pub amount_sats: i64,
    pub fiat_amount: Option<f64>,
    pub fiat_currency: Option<String>,
    pub fee: Option<f64>,
    pub fee_currency: Option<String>,
    pub match_state: MatchState,
    /// Derived at read time in the current default currency. Never stored.
    pub converted_fiat_amount: Option<f64>,
    /// Derived at read time in the current default currency. Never stored;
    /// BTC/XBT fees keep their satoshi amount.
    pub converted_fee_amount: Option<f64>,
}
/// The seven exchange KPIs shared by the list and detail screens.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExchangeKpis {
    pub bought: ExchangeKpiMetric,
    pub sold: ExchangeKpiMetric,
    pub rewarded: ExchangeKpiMetric,
    pub withdrawn: ExchangeKpiMetric,
    pub deposited: ExchangeKpiMetric,
    /// All fees expressed in BTC-equivalent satoshis; `fiat` is the historical
    /// default-currency fee total and `count` the number of fee-bearing rows.
    pub fees: ExchangeKpiMetric,
    /// Deposits/withdrawals with a non-unmatched reconciliation state.
    pub onchain_matched: ExchangeKpiMetric,
    /// All deposits/withdrawals, matched or not.
    pub onchain_total_count: i64,
    pub fiat_currency: String,
}
/// One page of exchange accounts with at least one ledger row, plus the global
/// KPIs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExchangeAccountList {
    pub page: TablePage<ExchangeAccountRow>,
    pub kpis: ExchangeKpis,
    pub conversion_warning: Option<String>,
}
/// Account detail header plus the KPIs that are independent of the current
/// table page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExchangeAccountDetail {
    pub account: ExchangeAccount,
    pub kpis: ExchangeKpis,
    pub conversion_warning: Option<String>,
}
/// Outcome of reconciling several exchange accounts in one request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExchangeReconcileBatchSummary {
    /// Number of exchange accounts reconciled successfully.
    pub reconciled: usize,
    /// Accounts that could not be reconciled, with their error.
    pub failed: Vec<ExchangeReconcileFailure>,
}
/// One exchange account that could not be reconciled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExchangeReconcileFailure {
    pub exchange_id: i64,
    /// Account name when it could still be resolved.
    pub name: Option<String>,
    /// User-facing description of the failure.
    pub error: String,
}
/// Query of the exchanges list table.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ExchangeAccountTableQuery {
    #[serde(flatten)]
    pub table: TableQuery,
}
/// Query of one exchange's transaction table.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ExchangeTransactionTableQuery {
    pub exchange_id: i64,
    #[serde(flatten)]
    pub table: TableQuery,
}
/// Manual mapping between CSV headers and canonical exchange fields.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportDataMapping {
    pub timestamp: String,
    /// `chrono` format string; empty means ISO 8601 / common formats.
    pub timestamp_format: String,
    pub amount: String,
    pub currency: String,
    #[serde(rename = "type")]
    pub tx_type: String,
    pub tx_hash: String,
    pub fiat_amount: String,
    pub fiat_currency: String,
    pub fee: String,
    pub fee_currency: String,
    pub description: String,
}
impl ImportDataMapping {
    pub fn is_complete(&self) -> bool {
        !self.timestamp.trim().is_empty()
            && !self.amount.trim().is_empty()
            && !self.currency.trim().is_empty()
            && !self.tx_type.trim().is_empty()
    }
}
/// One preview row returned while importing a CSV.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportDataPreviewRow {
    pub timestamp: i64,
    pub tx_type: ExchangeTxType,
    pub amount_sats: i64,
    pub currency: String,
    pub converted_fiat_amount: Option<f64>,
    pub converted_fiat_currency: Option<String>,
    pub tx_hash: Option<String>,
}
/// Result of reading and parsing a CSV for preview.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportDataPreview {
    pub headers: Vec<String>,
    pub row_count: usize,
    pub detected_parser_id: Option<String>,
    pub detected_parser_name: Option<String>,
    pub parsed_count: usize,
    pub skipped_non_btc: usize,
    pub preview: Vec<ImportDataPreviewRow>,
    pub converted_fiat_currency: String,
    pub conversion_warning: Option<String>,
}
/// Result of importing a CSV into an account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportDataSummary {
    pub exchange_id: i64,
    pub created: bool,
    pub inserted: usize,
    pub duplicates: usize,
    pub auto_linked: usize,
    pub skipped_non_btc: usize,
    pub conversion_warning: Option<String>,
}
/// Editable fields of a manually entered or edited ledger row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExchangeTransactionDraft {
    pub timestamp: i64,
    pub tx_type: ExchangeTxType,
    pub amount_sats: i64,
    pub currency: String,
    pub fiat_amount: Option<f64>,
    pub fiat_currency: Option<String>,
    /// Fee in `fee_currency` units; the service converts BTC/XBT fees to
    /// satoshis before storing them.
    pub fee: Option<f64>,
    pub fee_currency: Option<String>,
    pub tx_hash: Option<String>,
    pub description: Option<String>,
}
/// How an explicit duplicate fingerprint is resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExchangeDuplicateChoice {
    KeepBoth,
    Replace,
}
/// Save request of the transaction inspector.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExchangeTransactionSaveRequest {
    pub exchange_id: i64,
    pub transaction_id: Option<i64>,
    pub draft: ExchangeTransactionDraft,
    pub duplicate_choice: Option<ExchangeDuplicateChoice>,
}
/// Save result: either the stored row, or the duplicate that needs a choice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ExchangeTransactionSaveOutcome {
    Saved(Box<ExchangeTransaction>),
    Duplicate(ExchangeDuplicateInfo),
}
/// One on-chain link candidate shown in the manual linking modal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OnChainLinkCandidateView {
    pub txid: String,
    pub local_addresses: Vec<ExchangeCandidateAddress>,
    pub source: OnChainLinkSource,
    pub likeliness: f64,
    pub amount_delta_sats: Option<i64>,
    pub timestamp_delta_seconds: i64,
    pub known_movement_sats: i64,
    pub fee_sats: i64,
    pub block_time: i64,
    pub is_already_linked: bool,
    pub counterparty_address: Option<String>,
    pub counterparty_match: bool,
    pub counterparty_owned: bool,
    pub provider_match: bool,
    pub wallet_destination: bool,
    pub consolidation: bool,
    pub change: bool,
    pub confirmed: bool,
    pub price_deviation: Option<f64>,
}
/// How an on-chain gap index run found its transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExchangeGapIndexSource {
    /// The row named an uncached but valid txid that was fetched exactly.
    Exact,
    /// The one-hour address windows after the row were walked.
    Window,
}
/// One address whose gap walk failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExchangeGapIndexFailure {
    pub address: String,
    pub error: String,
}
/// Outcome of indexing the on-chain gap after one ledger row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExchangeGapIndexSummary {
    pub source: ExchangeGapIndexSource,
    /// Number of addresses visited by the window walk; one for the exact path.
    pub addresses: usize,
    /// Confirmed transactions fetched inside the window.
    pub fetched: usize,
    /// Transactions that were not already cached.
    pub inserted: usize,
    pub rate_limited: bool,
    pub truncated: bool,
    pub failures: Vec<ExchangeGapIndexFailure>,
}
/// Address displayed inside one candidate row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExchangeCandidateAddress {
    pub address: String,
    pub label: Option<String>,
}
/// Result of a manual link request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ExchangeLinkOutcome {
    Linked(Box<ExchangeTransaction>),
    Duplicate(ExchangeDuplicateInfo),
}
/// Relative weights and tolerances of the on-chain matching score.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OnChainLinkScoringSettings {
    /// Minimum rounded score for an automatic amount/date match, in
    /// `0.0..=1.0`. The default `1.0` demands a perfect, unambiguous score;
    /// lower values link more. Exact hashes bypass it.
    #[serde(default = "default_min_likeliness")]
    pub min_likeliness: f64,
    /// Penalty weight applied when the ledger row names a txid that does not
    /// match a candidate. Exact hash matches bypass scoring and always win.
    pub hash_weight: f64,
    pub amount_weight: f64,
    pub payment_output_weight: f64,
    pub fee_adjusted_amount_weight: f64,
    pub timestamp_weight: f64,
    pub direction_weight: f64,
    pub tx_shape_weight: f64,
    pub unmatched_weight: f64,
    pub ambiguity_weight: f64,
    #[serde(default = "default_counterparty_weight")]
    pub counterparty_weight: f64,
    #[serde(default = "default_counterparty_reuse_weight")]
    pub counterparty_reuse_weight: f64,
    #[serde(default = "default_provider_match_weight")]
    pub provider_match_weight: f64,
    #[serde(default = "default_wallet_destination_weight")]
    pub wallet_destination_weight: f64,
    #[serde(default = "default_price_plausibility_weight")]
    pub price_plausibility_weight: f64,
    #[serde(default = "default_fee_plausibility_weight")]
    pub fee_plausibility_weight: f64,
    #[serde(default = "default_change_weight")]
    pub change_weight: f64,
    #[serde(default = "default_pending_weight")]
    pub pending_weight: f64,
    pub amount_tolerance_sats: f64,
    pub timestamp_tolerance_hours: f64,
}
fn default_min_likeliness() -> f64 {
    1.0
}
fn default_counterparty_weight() -> f64 {
    0.26
}
fn default_counterparty_reuse_weight() -> f64 {
    0.06
}
fn default_provider_match_weight() -> f64 {
    0.05
}
fn default_wallet_destination_weight() -> f64 {
    0.04
}
fn default_price_plausibility_weight() -> f64 {
    0.08
}
fn default_fee_plausibility_weight() -> f64 {
    0.05
}
fn default_change_weight() -> f64 {
    0.03
}
fn default_pending_weight() -> f64 {
    0.05
}
impl Default for OnChainLinkScoringSettings {
    fn default() -> Self {
        Self {
            min_likeliness: default_min_likeliness(),
            hash_weight: 0.32,
            amount_weight: 0.12,
            payment_output_weight: 0.18,
            fee_adjusted_amount_weight: 0.12,
            timestamp_weight: 0.10,
            direction_weight: 0.08,
            tx_shape_weight: 0.05,
            unmatched_weight: 0.02,
            ambiguity_weight: 0.01,
            counterparty_weight: default_counterparty_weight(),
            counterparty_reuse_weight: default_counterparty_reuse_weight(),
            provider_match_weight: default_provider_match_weight(),
            wallet_destination_weight: default_wallet_destination_weight(),
            price_plausibility_weight: default_price_plausibility_weight(),
            fee_plausibility_weight: default_fee_plausibility_weight(),
            change_weight: default_change_weight(),
            pending_weight: default_pending_weight(),
            amount_tolerance_sats: 5_000.0,
            timestamp_tolerance_hours: 168.0,
        }
    }
}
impl OnChainLinkScoringSettings {
    /// Whether every value is already in the range [`Self::normalized`]
    /// keeps: finite, non-negative weights and finite, positive tolerances.
    /// The settings screen uses this to auto-save only valid edits instead of
    /// silently normalizing them.
    pub fn is_valid(&self) -> bool {
        self.min_likeliness.is_finite()
            && (0.0..=1.0).contains(&self.min_likeliness)
            && [
                self.hash_weight,
                self.amount_weight,
                self.payment_output_weight,
                self.fee_adjusted_amount_weight,
                self.timestamp_weight,
                self.direction_weight,
                self.tx_shape_weight,
                self.unmatched_weight,
                self.ambiguity_weight,
                self.counterparty_weight,
                self.counterparty_reuse_weight,
                self.provider_match_weight,
                self.wallet_destination_weight,
                self.price_plausibility_weight,
                self.fee_plausibility_weight,
                self.change_weight,
                self.pending_weight,
            ]
            .into_iter()
            .all(|weight| weight.is_finite() && weight >= 0.0)
            && self.amount_tolerance_sats.is_finite()
            && self.amount_tolerance_sats > 0.0
            && self.timestamp_tolerance_hours.is_finite()
            && self.timestamp_tolerance_hours > 0.0
    }
    /// Normalize user input: weights cannot be negative and tolerances must
    /// remain positive.
    pub fn normalized(&self) -> Self {
        fn non_negative(value: f64) -> f64 {
            if value.is_finite() && value >= 0.0 {
                value
            } else {
                0.0
            }
        }
        fn positive(value: f64, fallback: f64) -> f64 {
            if value.is_finite() && value > 0.0 {
                value
            } else {
                fallback
            }
        }
        let defaults = Self::default();
        Self {
            min_likeliness: if self.min_likeliness.is_finite() {
                self.min_likeliness.clamp(0.0, 1.0)
            } else {
                defaults.min_likeliness
            },
            hash_weight: non_negative(self.hash_weight),
            amount_weight: non_negative(self.amount_weight),
            payment_output_weight: non_negative(self.payment_output_weight),
            fee_adjusted_amount_weight: non_negative(self.fee_adjusted_amount_weight),
            timestamp_weight: non_negative(self.timestamp_weight),
            direction_weight: non_negative(self.direction_weight),
            tx_shape_weight: non_negative(self.tx_shape_weight),
            unmatched_weight: non_negative(self.unmatched_weight),
            ambiguity_weight: non_negative(self.ambiguity_weight),
            counterparty_weight: non_negative(self.counterparty_weight),
            counterparty_reuse_weight: non_negative(self.counterparty_reuse_weight),
            provider_match_weight: non_negative(self.provider_match_weight),
            wallet_destination_weight: non_negative(self.wallet_destination_weight),
            price_plausibility_weight: non_negative(self.price_plausibility_weight),
            fee_plausibility_weight: non_negative(self.fee_plausibility_weight),
            change_weight: non_negative(self.change_weight),
            pending_weight: non_negative(self.pending_weight),
            amount_tolerance_sats: positive(
                self.amount_tolerance_sats,
                defaults.amount_tolerance_sats,
            ),
            timestamp_tolerance_hours: positive(
                self.timestamp_tolerance_hours,
                defaults.timestamp_tolerance_hours,
            ),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_scoring_matches_the_utxo_utils_weights() {
        let settings = OnChainLinkScoringSettings::default();
        assert_eq!(settings.min_likeliness, 1.0);
        assert_eq!(settings.hash_weight, 0.32);
        assert_eq!(settings.amount_tolerance_sats, 5_000.0);
        assert_eq!(settings.timestamp_tolerance_hours, 168.0);
    }
    #[test]
    fn scoring_normalization_rejects_negative_weights_and_zero_tolerances() {
        let settings = OnChainLinkScoringSettings {
            min_likeliness: 2.0,
            hash_weight: -1.0,
            amount_tolerance_sats: 0.0,
            timestamp_tolerance_hours: f64::NAN,
            ..OnChainLinkScoringSettings::default()
        }
        .normalized();
        assert_eq!(settings.min_likeliness, 1.0);
        assert_eq!(
            OnChainLinkScoringSettings {
                min_likeliness: f64::NAN,
                ..OnChainLinkScoringSettings::default()
            }
            .normalized()
            .min_likeliness,
            1.0,
        );
        assert_eq!(
            OnChainLinkScoringSettings {
                min_likeliness: -2.0,
                ..OnChainLinkScoringSettings::default()
            }
            .normalized()
            .min_likeliness,
            0.0,
        );
        assert_eq!(settings.hash_weight, 0.0);
        assert_eq!(settings.amount_tolerance_sats, 5_000.0);
        assert_eq!(settings.timestamp_tolerance_hours, 168.0);
    }
    #[test]
    fn scoring_validity_matches_the_normalized_ranges() {
        let defaults = OnChainLinkScoringSettings::default();
        assert!(defaults.is_valid());
        assert!(!OnChainLinkScoringSettings {
            hash_weight: -0.1,
            ..defaults.clone()
        }
        .is_valid(),);
        assert!(!OnChainLinkScoringSettings {
            amount_tolerance_sats: 0.0,
            ..defaults.clone()
        }
        .is_valid(),);
        assert!(!OnChainLinkScoringSettings {
            timestamp_tolerance_hours: f64::NAN,
            ..defaults.clone()
        }
        .is_valid(),);
        for min in [-0.1, 1.1, f64::NAN, f64::INFINITY] {
            assert!(
                !OnChainLinkScoringSettings {
                    min_likeliness: min,
                    ..defaults.clone()
                }
                .is_valid(),
                "min_likeliness {min} must be invalid",
            );
        }
    }
    #[test]
    fn old_scoring_json_uses_the_new_weight_defaults() {
        let mut value = serde_json::to_value(OnChainLinkScoringSettings::default()).unwrap(); // allow-unwrap: test setup.
        let object = value.as_object_mut().unwrap(); // allow-unwrap: test setup.
        for key in [
            "min_likeliness",
            "counterparty_weight",
            "counterparty_reuse_weight",
            "provider_match_weight",
            "wallet_destination_weight",
            "price_plausibility_weight",
            "fee_plausibility_weight",
            "change_weight",
            "pending_weight",
        ] {
            object.remove(key);
        }
        let decoded: OnChainLinkScoringSettings = serde_json::from_value(value).unwrap(); // allow-unwrap: test setup.
        assert_eq!(decoded.min_likeliness, 1.0);
        assert_eq!(decoded.counterparty_weight, 0.26);
        assert_eq!(decoded.counterparty_reuse_weight, 0.06);
        assert_eq!(decoded.provider_match_weight, 0.05);
        assert_eq!(decoded.wallet_destination_weight, 0.04);
        assert_eq!(decoded.price_plausibility_weight, 0.08);
        assert_eq!(decoded.fee_plausibility_weight, 0.05);
        assert_eq!(decoded.change_weight, 0.03);
        assert_eq!(decoded.pending_weight, 0.05);
    }
    #[test]
    fn csv_mapping_is_complete_only_with_required_fields() {
        assert!(!ImportDataMapping::default().is_complete());
        let mapping = ImportDataMapping {
            timestamp: "Date".into(),
            amount: "Amount".into(),
            currency: "Currency".into(),
            tx_type: "Type".into(),
            ..ImportDataMapping::default()
        };
        assert!(mapping.is_complete());
    }
}
