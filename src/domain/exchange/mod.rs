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
/// Target of a bulk exchange-account action: selected account ids, or every
/// listed account that has ledger rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ExchangeAccountBulkTarget {
    Selection { ids: Vec<i64> },
    All,
}
/// Target of a bulk ledger-transaction delete: selected transaction ids, or
/// every transaction of the requested account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ExchangeTransactionBulkTarget {
    Selection { ids: Vec<i64> },
    All,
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
    /// The row named a valid txid that was either cached or fetched exactly.
    Exact,
    /// The blocks around the nearest block to the row timestamp were walked.
    Window,
}
/// One address whose gap walk failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExchangeGapIndexFailure {
    pub address: String,
    pub error: String,
}
/// Outcome of indexing the surrounding blocks of one ledger row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExchangeGapIndexSummary {
    pub source: ExchangeGapIndexSource,
    /// Number of addresses visited by the window walk; an exact fetch that
    /// found nothing to walk counts as one.
    pub addresses: usize,
    /// Confirmed transactions returned by the exact fetch or selected inside
    /// the window.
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
/// Relative weights, tolerances, and minimum of the on-chain link score.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OnChainLinkScoringSettings {
    /// Minimum rounded score for an automatic amount/date match, in
    /// `0.0..=1.0`. The default `0.9` requires strong core evidence without
    /// demanding incidental properties. Exact hashes bypass it.
    pub min_match_score: f64,
    /// Weight of the best amount match, scaled by how specific that match is.
    pub amount_evidence_weight: f64,
    /// Weight of the timestamp proximity.
    pub timestamp_proximity_weight: f64,
    /// Weight of the flow tier (provider, wallet, exchange, or external flow).
    pub flow_tier_weight: f64,
    /// Weight of the counterparty tier (owned, familiar, or external match).
    pub counterparty_tier_weight: f64,
    pub amount_tolerance_sats: f64,
    pub timestamp_tolerance_hours: f64,
}
impl Default for OnChainLinkScoringSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}
impl OnChainLinkScoringSettings {
    /// Every default lives here; serde fills missing fields and
    /// [`Self::normalized`] falls back to the tolerances.
    const DEFAULT: Self = Self {
        min_match_score: 0.9,
        amount_evidence_weight: 0.4,
        timestamp_proximity_weight: 0.25,
        flow_tier_weight: 0.2,
        counterparty_tier_weight: 0.15,
        amount_tolerance_sats: 5_000.0,
        timestamp_tolerance_hours: 168.0,
    };
    /// Whether every value is already in the range [`Self::normalized`]
    /// keeps: finite, non-negative weights and finite, positive tolerances.
    /// The settings screen uses this to auto-save only valid edits instead of
    /// silently normalizing them.
    pub fn is_valid(&self) -> bool {
        self.min_match_score.is_finite()
            && (0.0..=1.0).contains(&self.min_match_score)
            && [
                self.amount_evidence_weight,
                self.timestamp_proximity_weight,
                self.flow_tier_weight,
                self.counterparty_tier_weight,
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
        Self {
            min_match_score: if self.min_match_score.is_finite() {
                self.min_match_score.clamp(0.0, 1.0)
            } else {
                Self::DEFAULT.min_match_score
            },
            amount_evidence_weight: non_negative(self.amount_evidence_weight),
            timestamp_proximity_weight: non_negative(self.timestamp_proximity_weight),
            flow_tier_weight: non_negative(self.flow_tier_weight),
            counterparty_tier_weight: non_negative(self.counterparty_tier_weight),
            amount_tolerance_sats: positive(
                self.amount_tolerance_sats,
                Self::DEFAULT.amount_tolerance_sats,
            ),
            timestamp_tolerance_hours: positive(
                self.timestamp_tolerance_hours,
                Self::DEFAULT.timestamp_tolerance_hours,
            ),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transaction_type_keys_round_trip() {
        for value in [
            ExchangeTxType::Buy,
            ExchangeTxType::Sell,
            ExchangeTxType::Reward,
            ExchangeTxType::Withdrawal,
            ExchangeTxType::Deposit,
            ExchangeTxType::Unknown,
        ] {
            assert_eq!(ExchangeTxType::from_str(value.as_str()), Some(value));
        }
        assert_eq!(ExchangeTxType::from_str("bogus"), None);
    }
    #[test]
    fn match_state_keys_round_trip() {
        for value in [
            MatchState::HashMatch,
            MatchState::AmountDateMatch,
            MatchState::ManualMatch,
            MatchState::Unmatched,
        ] {
            assert_eq!(MatchState::from_str(value.as_str()), Some(value));
        }
        assert_eq!(MatchState::from_str("bogus"), None);
    }
    #[test]
    fn link_source_keys_round_trip() {
        for value in [
            OnChainLinkSource::Hash,
            OnChainLinkSource::AmountDate,
            OnChainLinkSource::Manual,
        ] {
            assert_eq!(OnChainLinkSource::from_str(value.as_str()), Some(value));
        }
        assert_eq!(OnChainLinkSource::from_str("bogus"), None);
    }
    #[test]
    fn default_scoring_is_the_single_constant() {
        assert_eq!(
            OnChainLinkScoringSettings::default(),
            OnChainLinkScoringSettings::DEFAULT
        );
    }
    #[test]
    fn scoring_normalization_rejects_negative_weights_and_zero_tolerances() {
        let settings = OnChainLinkScoringSettings {
            min_match_score: 2.0,
            amount_evidence_weight: -1.0,
            amount_tolerance_sats: 0.0,
            timestamp_tolerance_hours: f64::NAN,
            ..OnChainLinkScoringSettings::default()
        }
        .normalized();
        assert_eq!(settings.min_match_score, 1.0);
        assert_eq!(
            OnChainLinkScoringSettings {
                min_match_score: f64::NAN,
                ..OnChainLinkScoringSettings::default()
            }
            .normalized()
            .min_match_score,
            OnChainLinkScoringSettings::DEFAULT.min_match_score,
        );
        assert_eq!(
            OnChainLinkScoringSettings {
                min_match_score: -2.0,
                ..OnChainLinkScoringSettings::default()
            }
            .normalized()
            .min_match_score,
            0.0,
        );
        assert_eq!(settings.amount_evidence_weight, 0.0);
        assert_eq!(
            settings.amount_tolerance_sats,
            OnChainLinkScoringSettings::DEFAULT.amount_tolerance_sats
        );
        assert_eq!(
            settings.timestamp_tolerance_hours,
            OnChainLinkScoringSettings::DEFAULT.timestamp_tolerance_hours
        );
    }
    #[test]
    fn scoring_validity_matches_the_normalized_ranges() {
        let defaults = OnChainLinkScoringSettings::default();
        assert!(defaults.is_valid());
        assert!(!OnChainLinkScoringSettings {
            amount_evidence_weight: -0.1,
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
                    min_match_score: min,
                    ..defaults.clone()
                }
                .is_valid(),
                "min_match_score {min} must be invalid",
            );
        }
    }
    #[test]
    fn old_scoring_json_uses_the_new_defaults() {
        let mut value = serde_json::to_value(OnChainLinkScoringSettings::default()).unwrap(); // allow-unwrap: test setup.
        let object = value.as_object_mut().unwrap(); // allow-unwrap: test setup.
        for key in [
            "min_match_score",
            "amount_evidence_weight",
            "timestamp_proximity_weight",
            "flow_tier_weight",
            "counterparty_tier_weight",
        ] {
            object.remove(key);
        }
        for key in [
            "min_likeliness",
            "hash_weight",
            "amount_weight",
            "payment_output_weight",
            "fee_adjusted_amount_weight",
            "timestamp_weight",
            "direction_weight",
            "tx_shape_weight",
            "unmatched_weight",
            "ambiguity_weight",
            "counterparty_weight",
            "counterparty_reuse_weight",
            "provider_match_weight",
            "wallet_destination_weight",
            "price_plausibility_weight",
            "fee_plausibility_weight",
            "change_weight",
            "pending_weight",
        ] {
            object.insert(key.to_string(), serde_json::json!(99.0));
        }
        let decoded: OnChainLinkScoringSettings = serde_json::from_value(value).unwrap(); // allow-unwrap: test setup.
        assert_eq!(decoded, OnChainLinkScoringSettings::DEFAULT);
    }
    #[test]
    fn missing_scoring_json_uses_the_defaults() {
        let decoded: OnChainLinkScoringSettings = serde_json::from_str("{}").unwrap(); // allow-unwrap: test setup.
        assert_eq!(decoded, OnChainLinkScoringSettings::DEFAULT);
    }
    #[test]
    fn scoring_json_round_trips_the_defaults() {
        let json = serde_json::to_string(&OnChainLinkScoringSettings::DEFAULT).unwrap(); // allow-unwrap: test setup.
        let decoded: OnChainLinkScoringSettings = serde_json::from_str(&json).unwrap(); // allow-unwrap: test setup.
        assert_eq!(decoded, OnChainLinkScoringSettings::DEFAULT);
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
