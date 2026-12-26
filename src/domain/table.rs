//! Shared backend-driven table query contract: pagination and sorting, used
//! by every data-table endpoint.
//!
//! A table endpoint takes one query struct that flattens [`TableQuery`] plus
//! its table-specific filters, and returns a [`TablePage`]. Page numbers are
//! 0-based here and 1-based in the UI.
use serde::{Deserialize, Serialize};
/// Rows per page of every data table in the application. Screens send it as
/// the table query's `page_size`; services still clamp it to their own
/// maximum.
pub const DEFAULT_PAGE_SIZE: u32 = 10;
/// Rows-per-page choice persisted per table. The decimal string is both the
/// SQLite value and the wire shape so stored data stays easy to inspect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TablePageSize {
    #[default]
    #[serde(rename = "10")]
    Ten,
    #[serde(rename = "25")]
    TwentyFive,
    #[serde(rename = "50")]
    Fifty,
    #[serde(rename = "100")]
    OneHundred,
    #[serde(rename = "500")]
    FiveHundred,
}
impl TablePageSize {
    pub const ALL: [Self; 5] = [
        Self::Ten,
        Self::TwentyFive,
        Self::Fifty,
        Self::OneHundred,
        Self::FiveHundred,
    ];
    pub const fn rows(self) -> u32 {
        match self {
            Self::Ten => 10,
            Self::TwentyFive => 25,
            Self::Fifty => 50,
            Self::OneHundred => 100,
            Self::FiveHundred => 500,
        }
    }
    #[cfg_attr(not(feature = "server"), allow(dead_code))]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ten => "10",
            Self::TwentyFive => "25",
            Self::Fifty => "50",
            Self::OneHundred => "100",
            Self::FiveHundred => "500",
        }
    }
    #[cfg_attr(not(feature = "server"), allow(dead_code))]
    pub fn from_value(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|size| size.as_str() == value)
    }
    pub fn from_rows(rows: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|size| size.rows() == rows)
    }
}
/// Stable screen+table identity for the persisted page-size preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TableId {
    #[serde(rename = "addresses.addresses")]
    Addresses,
    #[serde(rename = "exchanges.accounts")]
    ExchangeAccounts,
    #[serde(rename = "exchange_account_detail.transactions")]
    ExchangeTransactions,
    #[serde(rename = "historical_prices.prices")]
    HistoricalPrices,
    #[serde(rename = "settings.wallet_types.types")]
    WalletProviders,
    #[serde(rename = "settings.exchange_types.types")]
    ExchangeProviders,
    #[serde(rename = "funds_flow.links")]
    FlowLinks,
    #[serde(rename = "funds_flow.evidence")]
    FlowEvidence,
}
impl TableId {
    #[cfg_attr(not(feature = "server"), allow(dead_code))]
    pub const ALL: [Self; 8] = [
        Self::Addresses,
        Self::ExchangeAccounts,
        Self::ExchangeTransactions,
        Self::HistoricalPrices,
        Self::WalletProviders,
        Self::ExchangeProviders,
        Self::FlowLinks,
        Self::FlowEvidence,
    ];
    #[cfg_attr(not(feature = "server"), allow(dead_code))]
    pub const fn storage_key(self) -> &'static str {
        match self {
            Self::Addresses => "table_page_size.addresses.addresses",
            Self::ExchangeAccounts => "table_page_size.exchanges.accounts",
            Self::ExchangeTransactions => "table_page_size.exchange_account_detail.transactions",
            Self::HistoricalPrices => "table_page_size.historical_prices.prices",
            Self::WalletProviders => "table_page_size.settings.wallet_types.types",
            Self::ExchangeProviders => "table_page_size.settings.exchange_types.types",
            Self::FlowLinks => "table_page_size.funds_flow.links",
            Self::FlowEvidence => "table_page_size.funds_flow.evidence",
        }
    }
}
/// Persisted page size of every paginated table, kept `Copy` so
/// [`crate::domain::interface_settings::InterfaceSettings`] stays copyable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TablePageSizes {
    pub addresses: TablePageSize,
    pub exchange_accounts: TablePageSize,
    pub exchange_transactions: TablePageSize,
    pub historical_prices: TablePageSize,
    pub wallet_providers: TablePageSize,
    pub exchange_providers: TablePageSize,
    pub flow_links: TablePageSize,
    pub flow_evidence: TablePageSize,
}
impl TablePageSizes {
    pub fn get(self, table: TableId) -> TablePageSize {
        match table {
            TableId::Addresses => self.addresses,
            TableId::ExchangeAccounts => self.exchange_accounts,
            TableId::ExchangeTransactions => self.exchange_transactions,
            TableId::HistoricalPrices => self.historical_prices,
            TableId::WalletProviders => self.wallet_providers,
            TableId::ExchangeProviders => self.exchange_providers,
            TableId::FlowLinks => self.flow_links,
            TableId::FlowEvidence => self.flow_evidence,
        }
    }
    pub fn set(&mut self, table: TableId, size: TablePageSize) {
        match table {
            TableId::Addresses => self.addresses = size,
            TableId::ExchangeAccounts => self.exchange_accounts = size,
            TableId::ExchangeTransactions => self.exchange_transactions = size,
            TableId::HistoricalPrices => self.historical_prices = size,
            TableId::WalletProviders => self.wallet_providers = size,
            TableId::ExchangeProviders => self.exchange_providers = size,
            TableId::FlowLinks => self.flow_links = size,
            TableId::FlowEvidence => self.flow_evidence = size,
        }
    }
}
impl Default for TablePageSizes {
    fn default() -> Self {
        Self {
            addresses: TablePageSize::Ten,
            exchange_accounts: TablePageSize::Ten,
            exchange_transactions: TablePageSize::Ten,
            historical_prices: TablePageSize::Ten,
            wallet_providers: TablePageSize::Ten,
            exchange_providers: TablePageSize::Ten,
            flow_links: TablePageSize::Ten,
            flow_evidence: TablePageSize::Ten,
        }
    }
}
/// Sort direction of a table query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortDirection {
    Asc,
    /// Default direction, matching `TableQuery::default`.
    #[default]
    Desc,
}
impl SortDirection {
    /// The other direction; clicking the active sort column toggles to this.
    pub fn toggled(self) -> Self {
        match self {
            Self::Asc => Self::Desc,
            Self::Desc => Self::Asc,
        }
    }
    /// SQL keyword of the direction. This is a fixed allowlist value, never
    /// client input, so it is safe to place in an `ORDER BY` clause.
    #[cfg(feature = "server")]
    pub(crate) fn as_sql(self) -> &'static str {
        match self {
            Self::Asc => "ASC",
            Self::Desc => "DESC",
        }
    }
}
/// The part of a table request every listing shares: which page, sorted by
/// what. Table-specific filters (date ranges, owners, ...) are separate
/// typed fields of the endpoint's query struct.
///
/// `sort_by` is the client-facing key of a sortable column; each service
/// validates it against the repository's fixed allowlist before any SQL is
/// built.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TableQuery {
    /// 0-based page index.
    pub page: u32,
    /// Rows per page; services clamp it to their maximum.
    pub page_size: u32,
    /// Key of the sortable column, `None` for the table's default order.
    pub sort_by: Option<String>,
    /// Sort direction; ignored without `sort_by`.
    pub sort_dir: SortDirection,
}
impl Default for TableQuery {
    fn default() -> Self {
        Self {
            page: 0,
            page_size: DEFAULT_PAGE_SIZE,
            sort_by: None,
            sort_dir: SortDirection::Desc,
        }
    }
}
/// One page of a table listing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TablePage<T> {
    pub items: Vec<T>,
    /// Total rows matching the query's filters, across all pages.
    pub total: u64,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_query_defaults_to_the_first_unsorted_page() {
        let query = TableQuery::default();
        assert_eq!(DEFAULT_PAGE_SIZE, 10);
        assert_eq!(query.page, 0);
        assert_eq!(query.page_size, DEFAULT_PAGE_SIZE);
        assert_eq!(query.sort_by, None);
        assert_eq!(query.sort_dir, SortDirection::Desc);
    }
    #[test]
    fn missing_fields_deserialize_to_the_defaults() {
        let query: TableQuery = serde_json::from_str("{}").unwrap();
        assert_eq!(query, TableQuery::default());
    }
    #[test]
    fn table_page_sizes_offer_only_supported_rows_and_round_trip() {
        assert_eq!(
            TablePageSize::ALL.map(TablePageSize::rows),
            [10, 25, 50, 100, 500]
        );
        assert_eq!(TablePageSize::default(), TablePageSize::Ten);
        assert_eq!(TablePageSize::default().rows(), DEFAULT_PAGE_SIZE);
        for size in TablePageSize::ALL {
            assert_eq!(TablePageSize::from_value(size.as_str()), Some(size));
            assert_eq!(TablePageSize::from_rows(size.rows()), Some(size));
        }
        assert_eq!(TablePageSize::from_value("97"), None);
        assert_eq!(TablePageSize::from_rows(0), None);
    }
    #[test]
    fn table_ids_have_unique_storage_keys_and_default_to_ten() {
        let mut keys = std::collections::HashSet::new();
        let mut sizes = TablePageSizes::default();
        for table in TableId::ALL {
            assert!(keys.insert(table.storage_key()));
            assert_eq!(sizes.get(table), TablePageSize::Ten);
            sizes.set(table, TablePageSize::FiveHundred);
            assert_eq!(sizes.get(table), TablePageSize::FiveHundred);
        }
        assert_eq!(keys.len(), TableId::ALL.len());
        assert_eq!(
            serde_json::to_string(&TableId::WalletProviders).unwrap(), // allow-unwrap: test setup.
            "\"settings.wallet_types.types\"",
        );
        assert_eq!(
            serde_json::to_string(&TableId::ExchangeProviders).unwrap(), // allow-unwrap: test setup.
            "\"settings.exchange_types.types\"",
        );
        assert_eq!(
            TableId::WalletProviders.storage_key(),
            "table_page_size.settings.wallet_types.types",
        );
        assert_eq!(
            TableId::ExchangeProviders.storage_key(),
            "table_page_size.settings.exchange_types.types",
        );
    }
    #[test]
    fn sort_direction_serializes_lowercase_and_toggles() {
        assert_eq!(
            serde_json::to_string(&SortDirection::Asc).unwrap(),
            "\"asc\""
        );
        assert_eq!(
            serde_json::to_string(&SortDirection::Desc).unwrap(),
            "\"desc\""
        );
        assert_eq!(SortDirection::Asc.toggled(), SortDirection::Desc);
        assert_eq!(SortDirection::Desc.toggled(), SortDirection::Asc);
    }
}
