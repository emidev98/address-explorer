//! Domain types and validation for stored Bitcoin addresses.
use crate::domain::table::{TablePage, TableQuery};
#[cfg(feature = "server")]
use bitcoin::{Address as BitcoinAddress, Network};
use serde::{Deserialize, Serialize};
#[cfg(feature = "server")]
use std::str::FromStr;
/// Persisted, SQLite-normalized representation of a mempool address.
///
/// `exchange_id` and `wallet_id` are optional foreign keys into the
/// `exchanges_types` and `wallets_types` catalogs. At most one of them is set:
/// an address is unclassified, owned by a wallet, or owned by an exchange
/// (see `application::addresses` and the triggers defined by
/// `src/data/migrations/0010_addresses.sql`).
/// Exchange addresses are exempt from full transaction indexing and sync via
/// the reverse search in `application::transactions` instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StoredAddress {
    pub address: String,
    pub description: Option<String>,
    pub exchange_id: Option<i64>,
    pub wallet_id: Option<i64>,
    pub chain_funded_txo_count: i64,
    pub chain_funded_txo_sum: i64,
    pub chain_spent_txo_count: i64,
    pub chain_spent_txo_sum: i64,
    pub chain_tx_count: i64,
    pub mempool_funded_txo_count: i64,
    pub mempool_funded_txo_sum: i64,
    pub mempool_spent_txo_count: i64,
    pub mempool_spent_txo_sum: i64,
    pub mempool_tx_count: i64,
    /// Whether transaction indexing stopped on a mempool rate limit and the
    /// stored history is incomplete. The frontend shows a warning and offers
    /// resuming the walk, which continues from the oldest indexed
    /// transaction. Imports and stats refreshes never clear this flag.
    pub tx_index_rate_limited: bool,
}
/// Whether importing an address also indexes its transaction history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddressIndexingMode {
    /// Fetch and store the address transaction history after saving.
    Index,
    /// Store the address and its mempool statistics without fetching transactions.
    Skip,
}
/// Result of importing an address.
///
/// The import itself succeeded when this value exists; transaction indexing
/// is reported separately: it either completed, stopped early on a mempool
/// rate limit (`address.tx_index_rate_limited`), failed outright
/// (`sync_error`, e.g. the mempool being unreachable), or was skipped when
/// `indexing` is [`AddressIndexingMode::Skip`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressImportResult {
    pub address: StoredAddress,
    /// Human-readable indexing failure, `None` when the sync ran or was skipped.
    pub sync_error: Option<String>,
    /// Indexing mode used by the import.
    pub indexing: AddressIndexingMode,
}
/// Owner classification of one address — the "scope" of the addresses
/// table. The catalog id always identifies the owner; the name is resolved
/// for display and is `None` when the catalog row no longer exists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AddressScope {
    /// Not classified.
    Unassigned,
    /// Owned by a wallet.
    Wallet {
        id: i64,
        name: Option<String>,
        brand_color: Option<String>,
    },
    /// Owned by an exchange; such addresses sync through the reverse search
    /// instead of a full history walk.
    Exchange {
        id: i64,
        name: Option<String>,
        brand_color: Option<String>,
    },
}
impl AddressScope {
    /// Build the scope from the stored owner ids, the resolved catalog names,
    /// and their optional brand colors. The either-or invariant is enforced
    /// behind this boundary, so a (contradicting) pair of ids resolves to the
    /// exchange, matching the sync behavior keyed on `exchange_id`.
    /// Server-side: the mapping of stored rows to scopes happens in the
    /// service layer.
    #[cfg(feature = "server")]
    pub fn new(
        exchange_id: Option<i64>,
        wallet_id: Option<i64>,
        exchange_name: Option<String>,
        wallet_name: Option<String>,
        exchange_color: Option<String>,
        wallet_color: Option<String>,
    ) -> Self {
        if let Some(id) = exchange_id {
            return Self::Exchange {
                id,
                name: exchange_name,
                brand_color: exchange_color,
            };
        }
        if let Some(id) = wallet_id {
            return Self::Wallet {
                id,
                name: wallet_name,
                brand_color: wallet_color,
            };
        }
        Self::Unassigned
    }
    /// Whether the scope is an exchange.
    pub fn is_exchange(&self) -> bool {
        matches!(self, Self::Exchange { .. })
    }
}
/// Scope filter of the addresses table: the three states of the Scope
/// column's header toggle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AddressScopeFilter {
    /// Wallets, exchanges, and unclassified addresses (the default).
    #[default]
    All,
    /// Wallet-owned addresses only.
    Wallets,
    /// Exchange-owned addresses only.
    Exchanges,
}
impl AddressScopeFilter {
    /// Singular noun used by the empty-state messages of the page, e.g.
    /// `No wallet data`.
    pub fn empty_noun(self) -> &'static str {
        match self {
            Self::All => "address",
            Self::Wallets => "wallet",
            Self::Exchanges => "exchange",
        }
    }
}
/// Target of a bulk address action: explicit selected addresses, or every
/// listed address matching the requested scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum AddressBulkTarget {
    Selection { addresses: Vec<String> },
    All { scope: AddressScopeFilter },
}
/// One event of the addresses activity chart: a stored confirmed on-chain
/// transaction or an imported exchange purchase.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AddressActivityDetail {
    /// Confirmed transaction indexed for a listed address. The address is
    /// always present; its description is the display label when set.
    OnChain {
        address: String,
        description: Option<String>,
    },
    /// Buy row of the provider's imported ledger.
    ExchangePurchase { provider: String, amount_sats: i64 },
}
/// One dated point of the activity chart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressActivityPoint {
    /// UTC block time or ledger timestamp, in epoch seconds.
    pub time: i64,
    pub detail: AddressActivityDetail,
}
/// Activity data of the swapped chart: the window around the matching events
/// and the events themselves. The line prices of the window are fetched by
/// the screen from the stored price history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressActivity {
    /// Inclusive window start, 30 days before the earliest matching event.
    pub window_start: i64,
    /// Inclusive window end, one day after the latest matching event or now.
    pub window_end: i64,
    /// Matching events ordered by time.
    pub points: Vec<AddressActivityPoint>,
}
/// Query of the addresses overview endpoint: the shared table contract
/// (pagination and sorting), the scope filter, and whether the swapped chart
/// activity is requested.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AddressOverviewQuery {
    /// Page, page size, and sort of the table.
    #[serde(flatten)]
    pub table: TableQuery,
    /// Scope filter of the rows.
    pub scope: AddressScopeFilter,
    /// Include the activity chart window and its scope-filtered points. The
    /// screen sets this only while the swapped chart is visible.
    pub include_activity: bool,
}
/// One row of the addresses overview page.
///
/// The overview replicates the UTXO Utils addresses table: label, transaction
/// count, spendable balance, first/last transaction time, the address type,
/// and the owner scope. `spendable_balance_sats` derives from the stored
/// mempool chain statistics for wallets, and from the stored exchange ledger
/// balance for exchange-scoped addresses. Transaction figures come from the
/// local confirmed `transactions` store for wallets and unclassified
/// addresses; exchange rows use their provider's ledger deposits and
/// withdrawals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressOverviewItem {
    pub address: String,
    pub description: Option<String>,
    /// rust-bitcoin address type label (`p2pkh`, `p2sh`, `p2wpkh`, `p2wsh`,
    /// `p2tr`), `None` when the stored string fails to parse.
    pub address_type: Option<String>,
    /// `chain_funded_txo_sum - chain_spent_txo_sum` for wallets, or the
    /// stored exchange ledger balance for exchange-scoped addresses, in
    /// satoshis.
    pub spendable_balance_sats: i64,
    /// Confirmed on-chain transactions stored for wallet and unclassified
    /// rows; imported ledger deposits and withdrawals aggregated across every
    /// account of the provider for exchange-scoped rows.
    pub confirmed_tx_count: i64,
    /// `block_time` of the oldest stored confirmed transaction for wallet and
    /// unclassified rows; the oldest ledger deposit or withdrawal timestamp
    /// for exchange-scoped rows.
    pub first_tx_time: Option<i64>,
    /// `block_time` of the newest stored confirmed transaction for wallet and
    /// unclassified rows; the newest ledger deposit or withdrawal timestamp
    /// for exchange-scoped rows.
    pub last_tx_time: Option<i64>,
    /// Owner classification (wallet, exchange, or unclassified).
    pub scope: AddressScope,
    /// Whether transaction indexing stopped on a mempool rate limit; the UI
    /// warns and offers resuming the walk.
    pub tx_index_rate_limited: bool,
}
impl AddressOverviewItem {
    /// Whether the overview lists this row in the table and aggregates it in
    /// the holdings chart.
    ///
    /// Exchange-scoped addresses are only listed while their stored ledger
    /// balance is non-zero: the provider's balance and provider-wide ledger
    /// stats live on its alphabetically first address, and the other addresses
    /// would crowd the table without adding a separate row. Wallets and
    /// unclassified addresses stay listed at any balance. The backend's
    /// global address count applies the same rule, so the "Addresses" KPI
    /// matches the listed population.
    #[cfg_attr(not(feature = "server"), allow(dead_code))]
    pub fn is_listed(&self) -> bool {
        !self.scope.is_exchange() || self.spendable_balance_sats != 0
    }
}
/// Addresses overview: the table page, all rows for the charts, and the KPI
/// totals.
///
/// `items` contains every row matching the requested sorting and scope
/// filter, because the KPI cards and the holdings treemap derive from the
/// full listing. `page` is the requested slice of that same listing and
/// backs the table. The KPI totals describe the same filtered population, so
/// the cards track the table and the holdings treemap. The address count
/// excludes exchange-scoped addresses without a stored ledger balance, which
/// the overview never lists. An exchange row's transaction statistics are its
/// provider's ledger deposits and withdrawals. The balance total includes the
/// stored exchange ledger balances.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressOverview {
    /// Every listed row, in the requested order.
    pub items: Vec<AddressOverviewItem>,
    /// The requested table page of the listing.
    pub page: TablePage<AddressOverviewItem>,
    /// Stored addresses the overview lists for the requested scope: every
    /// wallet and unclassified address, plus exchange-scoped addresses with a
    /// non-zero ledger balance.
    pub address_count: i64,
    /// Transaction count of the filtered population: confirmed on-chain
    /// transactions for wallet and unclassified rows plus imported ledger
    /// deposits and withdrawals for exchange rows.
    pub tx_count: i64,
    /// Total spendable balance of those addresses, including exchange ledger
    /// balances, in satoshis.
    pub spendable_balance_sats: i64,
    /// Activity chart data of the same filtered population, when requested.
    /// Absent while the holdings treemap is the visible card.
    #[serde(default)]
    pub activity: Option<AddressActivity>,
}
/// Outcome of the import dialog's create-only save: importing an address
/// that is already stored is rejected instead of refreshing it (modifying a
/// stored address goes through the dialog's modify mode).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AddressSaveOutcome {
    /// The address was stored; `AddressImportResult::indexing` reports whether
    /// its transactions were indexed.
    Imported(Box<AddressImportResult>),
    /// The address already exists; nothing was stored.
    Duplicate,
}
/// Longest accepted `description` for an imported address.
const MAX_DESCRIPTION_LENGTH: usize = 200;
/// Invalid address or description input.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AddressInputError {
    /// The description exceeds [`MAX_DESCRIPTION_LENGTH`].
    #[error("The description is limited to {0} characters.")]
    DescriptionTooLong(usize),
    /// The address is blank.
    #[cfg_attr(not(feature = "server"), allow(dead_code))]
    #[error("Enter a Bitcoin address.")]
    Empty,
    /// The address does not parse.
    #[cfg_attr(not(feature = "server"), allow(dead_code))]
    #[error("Enter a valid Bitcoin address.")]
    Invalid,
    /// The address belongs to another network.
    #[cfg_attr(not(feature = "server"), allow(dead_code))]
    #[error("The address is not valid on Bitcoin mainnet.")]
    WrongNetwork,
}
/// Normalize the optional description of an address for storage.
///
/// Whitespace-only input means "no description". The length cap keeps the
/// addresses table free of unbounded text; the dialog surfaces a shortened,
/// actionable error for longer input.
#[cfg_attr(not(feature = "server"), allow(dead_code))]
pub fn normalize_description(
    description: Option<&str>,
) -> Result<Option<String>, AddressInputError> {
    let Some(description) = description else {
        return Ok(None);
    };
    let trimmed = description.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > MAX_DESCRIPTION_LENGTH {
        return Err(AddressInputError::DescriptionTooLong(
            MAX_DESCRIPTION_LENGTH,
        ));
    }
    Ok(Some(trimmed.to_string()))
}
/// Validate and canonicalize a Bitcoin mainnet address with rust-bitcoin.
///
/// This runs on the server only: the browser build does not compile
/// rust-bitcoin's C dependencies, and clients send addresses through
/// `save_address_api`, which performs this validation before any network call.
#[cfg(feature = "server")]
pub fn validate_bitcoin_address(value: &str) -> Result<String, AddressInputError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(AddressInputError::Empty);
    }
    let address = BitcoinAddress::from_str(trimmed).map_err(|_| AddressInputError::Invalid)?;
    let address = address
        .require_network(Network::Bitcoin)
        .map_err(|_| AddressInputError::WrongNetwork)?;
    Ok(address.to_string())
}
/// Address type label of a stored address (`p2pkh`, `p2sh`, `p2wpkh`,
/// `p2wsh`, `p2tr`), matching the labels UTXO Utils shows in its Type column.
///
/// The type derives from the script embedded in the address string, so no
/// network check is needed and an unparseable stored value yields `None`
/// instead of an error. Server-only, like [`validate_bitcoin_address`].
#[cfg(feature = "server")]
pub fn address_type_label(value: &str) -> Option<&'static str> {
    use bitcoin::address::AddressType;
    let address = BitcoinAddress::from_str(value.trim()).ok()?;
    match address.assume_checked().address_type()? {
        AddressType::P2pkh => Some("p2pkh"),
        AddressType::P2sh => Some("p2sh"),
        AddressType::P2wpkh => Some("p2wpkh"),
        AddressType::P2wsh => Some("p2wsh"),
        AddressType::P2tr => Some("p2tr"),
        _ => None,
    }
}
#[cfg(all(test, feature = "server"))]
mod tests {
    use super::{
        address_type_label, normalize_description, validate_bitcoin_address, AddressImportResult,
        AddressIndexingMode, AddressInputError, AddressOverviewQuery, AddressScopeFilter,
        StoredAddress,
    };
    use crate::domain::table::SortDirection;
    #[test]
    fn overview_query_flattens_the_shared_table_contract() {
        let query: AddressOverviewQuery = serde_json::from_str(
            r#"{"page":2,"page_size":10,"sort_by":"balance","sort_dir":"asc","scope":"wallets"}"#,
        )
        .unwrap();
        assert_eq!(query.table.page, 2);
        assert_eq!(query.table.page_size, 10);
        assert_eq!(query.table.sort_by.as_deref(), Some("balance"));
        assert_eq!(query.table.sort_dir, SortDirection::Asc);
        assert_eq!(query.scope, AddressScopeFilter::Wallets);
        assert!(!query.include_activity);
    }
    #[test]
    fn activity_is_opt_in_on_the_overview_query() {
        let query: AddressOverviewQuery =
            serde_json::from_str(r#"{"include_activity":true}"#).unwrap_or_default();
        assert!(query.include_activity);
    }
    #[test]
    fn scope_filters_have_singular_empty_state_nouns() {
        assert_eq!(AddressScopeFilter::All.empty_noun(), "address");
        assert_eq!(AddressScopeFilter::Wallets.empty_noun(), "wallet");
        assert_eq!(AddressScopeFilter::Exchanges.empty_noun(), "exchange");
    }
    #[test]
    fn accepts_mainnet_legacy_and_bech32_addresses() {
        assert_eq!(
            validate_bitcoin_address(" 1BoatSLRHtKNngkdXEeobR76b53LETtpyT ").unwrap(),
            "1BoatSLRHtKNngkdXEeobR76b53LETtpyT",
        );
        assert_eq!(
            validate_bitcoin_address("bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq").unwrap(),
            "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq",
        );
    }
    #[test]
    fn rejects_empty_invalid_and_testnet_addresses() {
        assert_eq!(validate_bitcoin_address(""), Err(AddressInputError::Empty));
        assert_eq!(
            validate_bitcoin_address("not-a-bitcoin-address"),
            Err(AddressInputError::Invalid)
        );
        assert_eq!(
            validate_bitcoin_address("mipcBbFg9gMiCh81Kj8tqqdgoZub1ZJRfn"),
            Err(AddressInputError::WrongNetwork)
        );
    }
    #[test]
    fn address_type_labels_match_the_utxo_utils_type_column() {
        use bitcoin::secp256k1::{Secp256k1, XOnlyPublicKey};
        use bitcoin::{
            Address as BitcoinAddress, CompressedPublicKey, Network, PublicKey, ScriptBuf,
        };
        use std::str::FromStr;
        let public_key = PublicKey::from_str(
            "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
        )
        .unwrap();
        let compressed = CompressedPublicKey::from_str(
            "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
        )
        .unwrap();
        let script = ScriptBuf::from_hex(
            "51210379be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f8179851ae",
        )
        .unwrap();
        let internal_key = XOnlyPublicKey::from_str(
            "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
        )
        .unwrap();
        let p2pkh = BitcoinAddress::p2pkh(public_key, Network::Bitcoin);
        assert_eq!(address_type_label(&p2pkh.to_string()), Some("p2pkh"));
        let p2sh = BitcoinAddress::p2sh(&script, Network::Bitcoin).unwrap();
        assert_eq!(address_type_label(&p2sh.to_string()), Some("p2sh"));
        let p2wpkh = BitcoinAddress::p2wpkh(&compressed, Network::Bitcoin);
        assert_eq!(address_type_label(&p2wpkh.to_string()), Some("p2wpkh"));
        let p2wsh = BitcoinAddress::p2wsh(&script, Network::Bitcoin);
        assert_eq!(address_type_label(&p2wsh.to_string()), Some("p2wsh"));
        let p2tr = BitcoinAddress::p2tr(&Secp256k1::new(), internal_key, None, Network::Bitcoin);
        assert_eq!(address_type_label(&p2tr.to_string()), Some("p2tr"));
        assert_eq!(address_type_label("not-a-bitcoin-address"), None);
    }
    #[test]
    fn indexing_mode_uses_stable_wire_values_and_result_round_trips() {
        assert_eq!(
            serde_json::to_string(&AddressIndexingMode::Index).unwrap(), // allow-unwrap: test serialization.
            "\"index\""
        );
        assert_eq!(
            serde_json::to_string(&AddressIndexingMode::Skip).unwrap(), // allow-unwrap: test serialization.
            "\"skip\""
        );
        assert_eq!(
            serde_json::from_str::<AddressIndexingMode>("\"skip\"").unwrap(), // allow-unwrap: test parse.
            AddressIndexingMode::Skip
        );
        let result = AddressImportResult {
            address: StoredAddress::default(),
            sync_error: None,
            indexing: AddressIndexingMode::Skip,
        };
        let encoded = serde_json::to_string(&result).unwrap(); // allow-unwrap: test serialization.
        let decoded: AddressImportResult = serde_json::from_str(&encoded).unwrap(); // allow-unwrap: test parse.
        assert_eq!(decoded, result);
        assert_eq!(decoded.indexing, AddressIndexingMode::Skip);
    }
    #[test]
    fn descriptions_are_trimmed_empty_means_none_and_capped() {
        assert_eq!(normalize_description(None).unwrap(), None);
        assert_eq!(normalize_description(Some("  ")).unwrap(), None);
        assert_eq!(
            normalize_description(Some("  Binance hot wallet 3 ")).unwrap(),
            Some("Binance hot wallet 3".to_string()),
        );
        let too_long = "x".repeat(201);
        assert_eq!(
            normalize_description(Some(&too_long)),
            Err(AddressInputError::DescriptionTooLong(200))
        );
        let at_cap = "x".repeat(200);
        assert_eq!(
            normalize_description(Some(&at_cap)).unwrap(),
            Some(at_cap.clone())
        );
    }
}
