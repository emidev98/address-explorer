//! Address service: import, list, and delete stored Bitcoin addresses.
//!
//! The service owns the address workflow: input validation, the owner
//! classification rules, the mempool stats fetch, and the persistence of the
//! imported address. SQL stays in `data::repositories::addresses`; the
//! mempool wire model is mapped to the domain entity at this boundary.
use crate::application::transactions::TransactionService;
use crate::clients::mempool::bitcoin::types::Address as MempoolAddress;
use crate::clients::mempool::error::MempoolError;
use crate::clients::mempool::{config::MempoolConfig, Mempool};
use crate::data::repositories::{addresses as address_repository, catalogs as catalog_repository};
use crate::data::{Database, DatabaseError};
use crate::domain::address::{
    address_type_label, normalize_description, validate_bitcoin_address, AddressActivity,
    AddressBulkTarget, AddressImportResult, AddressIndexingMode, AddressInputError,
    AddressOverview, AddressOverviewItem, AddressOverviewQuery, AddressScope, AddressScopeFilter,
    StoredAddress,
};
use crate::domain::civil_time::{self, SECONDS_PER_DAY};
use crate::domain::table::TablePage;
/// Largest table page the addresses overview may return.
const MAX_PAGE_SIZE: u32 = 500;
/// Failures of the address service.
#[derive(Debug, thiserror::Error)]
pub enum AddressServiceError {
    /// User-facing input failure from the address domain.
    #[error("{0}")]
    AddressInput(#[from] AddressInputError),
    /// User-facing validation failure for the owner classification.
    #[error("{0}")]
    Validation(String),
    /// The import dialog is create-only: the address is already stored and
    /// must be changed through the modify flow instead.
    #[error("address already exists")]
    AlreadyExists,
    #[error("address not found")]
    NotFound,
    #[error("address was not stored")]
    NotStored,
    /// Client sort key outside the repository's allowlist.
    #[error("unknown sort column: {0}")]
    InvalidSortColumn(String),
    #[error("database access failed: {0}")]
    Database(#[from] DatabaseError),
    #[error("mempool request failed: {0}")]
    Mempool(#[from] MempoolError),
}
/// Listed addresses matching a table scope, using the same ordering and
/// listed-row predicate as the overview.
pub fn listed_addresses_for_scope(
    database: &Database,
    scope: AddressScopeFilter,
) -> Result<Vec<String>, DatabaseError> {
    let rows = address_repository::list_overview_rows(
        database,
        &address_repository::AddressOverviewFilter { sort: None, scope },
    )?;
    Ok(rows
        .iter()
        .map(overview_item)
        .filter(AddressOverviewItem::is_listed)
        .map(|item| item.address)
        .collect())
}
/// Facade over the addresses repository and the mempool client.
pub struct AddressService {
    database: Database,
    mempool: Mempool,
}
impl AddressService {
    /// Connect the mempool client with its default configuration.
    pub fn connect(database: Database) -> Self {
        Self {
            database,
            mempool: Mempool::new(MempoolConfig {
                timeout: Some(std::time::Duration::from_secs(
                    crate::security::policy::current().external_timeout_secs,
                )),
                max_response_bytes: crate::security::policy::current().external_response_max_bytes
                    as usize,
                ..MempoolConfig::default()
            }),
        }
    }
    /// Addresses overview: the table page, all rows for the charts, and the
    /// KPI totals.
    ///
    /// The rows are sorted, scope-filtered, and paged in the backend
    ///; the sort key is validated against
    /// the repository's allowlist before any SQL is built. The overview
    /// still returns every listed row because the KPI cards and the holdings
    /// chart derive from the full listing, while `page` is just the requested
    /// table slice. The KPI totals cover the same filtered population, so the
    /// cards follow the scope filter. Exchange rows report their provider's
    /// ledger deposits and withdrawals; wallet and unclassified rows report
    /// their own confirmed on-chain transactions. No network access.
    pub fn addresses_overview(
        &self,
        query: &AddressOverviewQuery,
    ) -> Result<AddressOverview, AddressServiceError> {
        let sort = match query.table.sort_by.as_deref() {
            None => None,
            Some(key) => Some((
                address_repository::AddressSortColumn::from_key(key)
                    .ok_or_else(|| AddressServiceError::InvalidSortColumn(key.to_string()))?,
                query.table.sort_dir,
            )),
        };
        let rows = address_repository::list_overview_rows(
            &self.database,
            &address_repository::AddressOverviewFilter {
                sort,
                scope: query.scope,
            },
        )?;
        let (address_count, tx_count, spendable_balance_sats) =
            address_repository::overview_totals(&self.database, query.scope)?;
        let items = rows
            .iter()
            .map(overview_item)
            .filter(AddressOverviewItem::is_listed)
            .collect::<Vec<_>>();
        let total = items.len() as u64;
        let page_size = query.table.page_size.clamp(1, MAX_PAGE_SIZE);
        let offset = u64::from(query.table.page)
            .saturating_mul(u64::from(page_size))
            .min(usize::MAX as u64) as usize;
        let page_items = items
            .iter()
            .skip(offset)
            .take(page_size as usize)
            .cloned()
            .collect();
        let activity = query
            .include_activity
            .then(|| address_activity(&self.database, query.scope))
            .transpose()?;
        Ok(AddressOverview {
            items,
            page: TablePage {
                items: page_items,
                total,
            },
            address_count,
            tx_count,
            spendable_balance_sats,
            activity,
        })
    }
    /// Delete stored addresses; their transactions cascade away with them.
    /// Empty selections are rejected and duplicate addresses are collapsed
    /// before the atomic batch delete.
    pub fn delete_addresses(
        &self,
        target: &AddressBulkTarget,
    ) -> Result<usize, AddressServiceError> {
        let addresses = match target {
            AddressBulkTarget::Selection { addresses } => {
                let mut addresses = addresses.clone();
                addresses.sort();
                addresses.dedup();
                if addresses.is_empty() {
                    return Err(AddressServiceError::Validation(
                        "Select at least one address.".to_string(),
                    ));
                }
                addresses
            }
            AddressBulkTarget::All { scope } => listed_addresses_for_scope(&self.database, *scope)?,
        };
        Ok(address_repository::delete_addresses(
            &self.database,
            &addresses,
        )?)
    }
    /// Import an address, optionally indexing its transaction history.
    ///
    /// This is the use case behind the import dialog's confirm actions. The
    /// import is create-only: an address that is already stored is rejected
    /// with [`AddressServiceError::AlreadyExists`] without touching it —
    /// changing a stored address goes through [`Self::update_address`]. A
    /// new address is validated and stored first, then the transaction
    /// service indexes its history unless the caller requested
    /// [`AddressIndexingMode::Skip`] (the reverse search applies to
    /// exchange-owned addresses when indexing is requested). Transaction
    /// indexing never fails the import — the address is already stored at
    /// that point — so its outcome is reported inside the result: complete,
    /// paused on a mempool rate limit (`tx_index_rate_limited` on the
    /// returned entity), failed (`sync_error`), or skipped (`indexing`).
    pub async fn import_address_with_indexing(
        &self,
        address: &str,
        description: Option<&str>,
        exchange_id: Option<i64>,
        wallet_id: Option<i64>,
        indexing: AddressIndexingMode,
    ) -> Result<AddressImportResult, AddressServiceError> {
        let canonical = validate_bitcoin_address(address)?;
        if address_repository::get_address(&self.database, &canonical)?.is_some() {
            return Err(AddressServiceError::AlreadyExists);
        }
        let entity = self
            .import_address(&canonical, description, exchange_id, wallet_id)
            .await?;
        let sync_error = match indexing {
            AddressIndexingMode::Index => TransactionService::connect(self.database.clone())
                .sync_address_transactions(&entity.address)
                .await
                .err()
                .map(|error| error.to_string()),
            AddressIndexingMode::Skip => None,
        };
        let address = address_repository::get_address(&self.database, &entity.address)?
            .ok_or(AddressServiceError::NotStored)?;
        Ok(AddressImportResult {
            address,
            sync_error,
            indexing,
        })
    }
    /// Update the description and owner classification of a stored address.
    ///
    /// This is the use case behind the dialog's modify mode: the editable
    /// details change without touching the mempool statistics. Changing the
    /// owner to an exchange (or between exchange providers) purges the
    /// address's previously indexed on-chain transactions in the same
    /// database transaction, so only the related set remains after the
    /// reverse search. No network access.
    pub fn update_address(
        &self,
        address: &str,
        description: Option<&str>,
        exchange_id: Option<i64>,
        wallet_id: Option<i64>,
    ) -> Result<StoredAddress, AddressServiceError> {
        let address = validate_bitcoin_address(address)?;
        let description = normalize_description(description)?;
        validate_owner(&self.database, exchange_id, wallet_id)
            .map_err(AddressServiceError::Validation)?;
        if !address_repository::update_address_details(
            &self.database,
            &address,
            description.as_deref(),
            exchange_id,
            wallet_id,
        )? {
            return Err(AddressServiceError::NotFound);
        }
        address_repository::get_address(&self.database, &address)?
            .ok_or(AddressServiceError::NotStored)
    }
    /// Validate, fetch, and store a new address with its optional classification.
    ///
    /// Fails with [`AddressServiceError::AlreadyExists`] when the address is
    /// already stored or was stored concurrently; the existing row is left
    /// untouched.
    pub async fn import_address(
        &self,
        address: &str,
        description: Option<&str>,
        exchange_id: Option<i64>,
        wallet_id: Option<i64>,
    ) -> Result<StoredAddress, AddressServiceError> {
        let address = validate_bitcoin_address(address)?;
        let description = normalize_description(description)?;
        validate_owner(&self.database, exchange_id, wallet_id)
            .map_err(AddressServiceError::Validation)?;
        let mempool_address = self.mempool.bitcoin.addresses.get_address(&address).await?;
        let mut entity = entity_from_mempool(mempool_address);
        entity.description = description;
        entity.exchange_id = exchange_id;
        entity.wallet_id = wallet_id;
        if !address_repository::insert_address_if_new(&self.database, &entity)? {
            return Err(AddressServiceError::AlreadyExists);
        }
        address_repository::get_address(&self.database, &address)?
            .ok_or(AddressServiceError::NotStored)
    }
}
/// Build the activity chart data of one scope: the window around the matching
/// events and the events themselves.
///
/// Only stored rows are read, so this stays synchronous and offline. The
/// returned window starts thirty days before the earliest match and ends one
/// day after the latest, capped at the current time; no match for the scope
/// opens the current UTC year instead.
fn address_activity(
    database: &Database,
    scope: AddressScopeFilter,
) -> Result<AddressActivity, AddressServiceError> {
    let now = civil_time::now_epoch_seconds();
    let range = address_repository::activity_time_range(database, scope)?;
    let (window_start, window_end) = activity_window(range, now);
    let points = address_repository::list_activity(database, scope, window_start, window_end)?;
    Ok(AddressActivity {
        window_start,
        window_end,
        points,
    })
}
/// Chart window around the matching activity events, bounded at `now`.
///
/// An event range expands to thirty days of price context before its first
/// timestamp and one day after its last. A range that would start in the
/// future falls back to the current year, like the no-event case.
fn activity_window(range: Option<(i64, i64)>, now: i64) -> (i64, i64) {
    const CONTEXT_SECONDS: i64 = 30 * SECONDS_PER_DAY;
    let Some((first, last)) = range else {
        return (start_of_year(now), now);
    };
    let start = first.saturating_sub(CONTEXT_SECONDS);
    let end = last.saturating_add(SECONDS_PER_DAY).min(now);
    if start < end {
        (start, end)
    } else {
        (start_of_year(now), now)
    }
}
/// Start of the UTC year containing `now`.
fn start_of_year(now: i64) -> i64 {
    let (year, _, _) = civil_time::civil_from_days(now.div_euclid(SECONDS_PER_DAY));
    civil_time::epoch_seconds(year, 1, 1, 0, 0, 0)
}
/// Validate and canonicalize an address without storing it.
///
/// The import dialog calls this before pasting a clipboard value so invalid
/// text never reaches the dialog input.
pub fn validate_address(value: &str) -> Result<String, AddressServiceError> {
    Ok(validate_bitcoin_address(value)?)
}
/// Map one repository overview row to the page's item: the spendable
/// balance derives from the stored mempool chain statistics and the address
/// type from the address string; everything else rides along.
fn overview_item(row: &address_repository::AddressOverviewRow) -> AddressOverviewItem {
    let entity = &row.entity;
    AddressOverviewItem {
        address: entity.address.clone(),
        description: entity.description.clone(),
        address_type: address_type_label(&entity.address).map(str::to_string),
        spendable_balance_sats: row.spendable_balance_sats,
        confirmed_tx_count: row.confirmed_tx_count,
        first_tx_time: row.first_tx_time,
        last_tx_time: row.last_tx_time,
        scope: AddressScope::new(
            entity.exchange_id,
            entity.wallet_id,
            row.exchange_name.clone(),
            row.wallet_name.clone(),
            row.exchange_color.clone(),
            row.wallet_color.clone(),
        ),
        tx_index_rate_limited: entity.tx_index_rate_limited,
    }
}
/// Map the mempool wire model into the domain entity. This is the only place
/// where the external address schema crosses into the application.
fn entity_from_mempool(value: MempoolAddress) -> StoredAddress {
    StoredAddress {
        address: value.address,
        description: None,
        exchange_id: None,
        wallet_id: None,
        chain_funded_txo_count: value.chain_stats.funded_txo_count,
        chain_funded_txo_sum: value.chain_stats.funded_txo_sum,
        chain_spent_txo_count: value.chain_stats.spent_txo_count,
        chain_spent_txo_sum: value.chain_stats.spent_txo_sum,
        chain_tx_count: value.chain_stats.tx_count,
        mempool_funded_txo_count: value.mempool_stats.funded_txo_count,
        mempool_funded_txo_sum: value.mempool_stats.funded_txo_sum,
        mempool_spent_txo_count: value.mempool_stats.spent_txo_count,
        mempool_spent_txo_sum: value.mempool_stats.spent_txo_sum,
        mempool_tx_count: value.mempool_stats.tx_count,
        tx_index_rate_limited: false,
    }
}
/// Validate the optional exchange/wallet owner reference of an address.
///
/// An address belongs to at most one owner (`exchange_id`, `wallet_id`), both
/// ids must reference existing catalog rows, and no id means "unclassified".
/// The database foreign keys and the `addresses` triggers enforce the same
/// invariants behind this boundary.
fn validate_owner(
    database: &Database,
    exchange_id: Option<i64>,
    wallet_id: Option<i64>,
) -> Result<(), String> {
    if exchange_id.is_some() && wallet_id.is_some() {
        return Err(
            "An address can belong to either an exchange or a wallet, not both.".to_string(),
        );
    }
    if let Some(id) = exchange_id {
        let exists = catalog_repository::exchange_provider_exists(database, id)
            .map_err(|err| err.to_string())?;
        if !exists {
            return Err(format!("Unknown exchange provider with id {id}."));
        }
    }
    if let Some(id) = wallet_id {
        let exists = catalog_repository::wallet_provider_exists(database, id)
            .map_err(|err| err.to_string())?;
        if !exists {
            return Err(format!("Unknown wallet provider with id {id}."));
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::clients::mempool::bitcoin::types::StatsInfo;
    use crate::clients::mempool::Mempool;
    use crate::domain::address::AddressScopeFilter;
    use crate::domain::civil_time::epoch_seconds;
    use crate::domain::table::TableQuery;
    use dioxus::server::axum::{extract::Path, routing::get, Json, Router};
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    #[test]
    fn overview_item_maps_the_repository_row() {
        let mut entity = StoredAddress {
            address: "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq".to_string(),
            description: Some("Savings".to_string()),
            ..StoredAddress::default()
        };
        entity.chain_funded_txo_sum = 150_000;
        entity.chain_spent_txo_sum = 50_000;
        let mut row = address_repository::AddressOverviewRow {
            entity,
            exchange_name: None,
            wallet_name: Some("Ledger".to_string()),
            exchange_color: None,
            wallet_color: Some("#1D1D1B".to_string()),
            confirmed_tx_count: 3,
            first_tx_time: Some(1_600_000_000),
            last_tx_time: Some(1_700_000_000),
            spendable_balance_sats: 100_000,
        };
        row.entity.wallet_id = Some(1);
        let item = overview_item(&row);
        assert_eq!(item.address, "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq");
        assert_eq!(item.description.as_deref(), Some("Savings"));
        assert_eq!(item.address_type.as_deref(), Some("p2wpkh"));
        assert_eq!(item.spendable_balance_sats, 100_000);
        assert_eq!(item.confirmed_tx_count, 3);
        assert_eq!(item.first_tx_time, Some(1_600_000_000));
        assert_eq!(item.last_tx_time, Some(1_700_000_000));
        assert_eq!(
            item.scope,
            AddressScope::Wallet {
                id: 1,
                name: Some("Ledger".to_string()),
                brand_color: Some("#1D1D1B".to_string()),
            },
        );
        assert!(!item.scope.is_exchange());
        assert!(!item.tx_index_rate_limited);
    }
    #[test]
    fn scope_prefers_the_exchange_on_a_contradicting_owner_pair() {
        let scope = AddressScope::new(
            Some(1),
            Some(2),
            Some("Binance".to_string()),
            None,
            Some("#F0B90B".to_string()),
            None,
        );
        assert!(scope.is_exchange());
    }
    #[test]
    fn overview_item_uses_the_zeroed_repository_balance_for_exchanges() {
        let mut entity = StoredAddress {
            address: "bc1qexchange".to_string(),
            exchange_id: Some(1),
            ..StoredAddress::default()
        };
        entity.chain_funded_txo_sum = 150_000;
        entity.chain_spent_txo_sum = 50_000;
        let row = address_repository::AddressOverviewRow {
            entity,
            exchange_name: Some("Binance".to_string()),
            wallet_name: None,
            exchange_color: Some("#F0B90B".to_string()),
            wallet_color: None,
            confirmed_tx_count: 4,
            first_tx_time: None,
            last_tx_time: None,
            spendable_balance_sats: 0,
        };
        let item = overview_item(&row);
        assert!(item.scope.is_exchange());
        assert_eq!(item.spendable_balance_sats, 0);
        assert_eq!(item.confirmed_tx_count, 4);
    }
    #[test]
    fn overview_pages_the_listing_and_clamps_the_page_size() {
        assert_eq!(MAX_PAGE_SIZE, 500);
        let database = Database::open_in_memory().unwrap();
        for index in 0..15 {
            address_repository::insert_address(
                &database,
                &StoredAddress {
                    address: format!("bc1qpage{index:02}"),
                    chain_funded_txo_sum: index,
                    ..StoredAddress::default()
                },
            )
            .unwrap();
        }
        let service = AddressService::connect(database);
        let query = AddressOverviewQuery {
            table: TableQuery {
                page: 0,
                page_size: 10,
                ..TableQuery::default()
            },
            scope: AddressScopeFilter::All,
            include_activity: false,
        };
        let first = service.addresses_overview(&query).unwrap();
        assert_eq!(first.items.len(), 15);
        assert_eq!(first.page.total, 15);
        assert_eq!(first.page.items.len(), 10);
        let second = service
            .addresses_overview(&AddressOverviewQuery {
                table: TableQuery {
                    page: 1,
                    page_size: 10,
                    ..TableQuery::default()
                },
                scope: AddressScopeFilter::All,
                include_activity: false,
            })
            .unwrap();
        assert_eq!(second.page.items.len(), 5);
        assert!(!first.page.items.iter().any(|first_item| {
            second
                .page
                .items
                .iter()
                .any(|second_item| second_item.address == first_item.address)
        }),);
        let clamped = service
            .addresses_overview(&AddressOverviewQuery {
                table: TableQuery {
                    page: 0,
                    page_size: 0,
                    ..TableQuery::default()
                },
                scope: AddressScopeFilter::All,
                include_activity: false,
            })
            .unwrap();
        assert_eq!(clamped.page.items.len(), 1);
        assert_eq!(clamped.page.total, 15);
        let past_end = service
            .addresses_overview(&AddressOverviewQuery {
                table: TableQuery {
                    page: 9,
                    page_size: 10,
                    ..TableQuery::default()
                },
                scope: AddressScopeFilter::All,
                include_activity: false,
            })
            .unwrap();
        assert!(past_end.page.items.is_empty());
        assert_eq!(past_end.page.total, 15);
    }
    #[test]
    fn owner_validation_rejects_conflicting_and_unknown_ids() {
        let database = Database::open_in_memory().unwrap();
        assert!(validate_owner(&database, Some(1), Some(2)).is_err());
        assert!(validate_owner(&database, Some(999), None).is_err());
        assert!(validate_owner(&database, None, Some(999)).is_err());
        assert!(validate_owner(&database, Some(1), None).is_ok());
        assert!(validate_owner(&database, None, Some(18)).is_ok());
        assert!(validate_owner(&database, None, None).is_ok());
    }
    #[test]
    fn mempool_wire_model_maps_into_the_domain_entity() {
        let wire = MempoolAddress {
            address: "bc1qexample".to_string(),
            chain_stats: StatsInfo {
                funded_txo_count: 1,
                funded_txo_sum: 2,
                spent_txo_count: 3,
                spent_txo_sum: 4,
                tx_count: 5,
            },
            mempool_stats: StatsInfo {
                funded_txo_count: 6,
                funded_txo_sum: 7,
                spent_txo_count: 8,
                spent_txo_sum: 9,
                tx_count: 10,
            },
        };
        let entity = entity_from_mempool(wire);
        assert_eq!(entity.address, "bc1qexample");
        assert_eq!(entity.chain_funded_txo_count, 1);
        assert_eq!(entity.chain_funded_txo_sum, 2);
        assert_eq!(entity.chain_spent_txo_count, 3);
        assert_eq!(entity.chain_spent_txo_sum, 4);
        assert_eq!(entity.chain_tx_count, 5);
        assert_eq!(entity.mempool_funded_txo_count, 6);
        assert_eq!(entity.mempool_funded_txo_sum, 7);
        assert_eq!(entity.mempool_spent_txo_count, 8);
        assert_eq!(entity.mempool_spent_txo_sum, 9);
        assert_eq!(entity.mempool_tx_count, 10);
        assert_eq!(entity.description, None);
        assert_eq!(entity.exchange_id, None);
        assert_eq!(entity.wallet_id, None);
    }
    #[test]
    fn deleting_no_addresses_is_rejected() {
        let service = AddressService::connect(Database::open_in_memory().unwrap());
        assert!(service
            .delete_addresses(&AddressBulkTarget::Selection {
                addresses: Vec::new(),
            })
            .is_err());
    }
    const NOW: i64 = epoch_seconds(2026, 12, 7, 12, 0, 0);
    #[test]
    fn activity_window_adds_a_month_and_a_day_of_context() {
        let first = epoch_seconds(2025, 3, 10, 8, 0, 0);
        let last = epoch_seconds(2025, 6, 20, 9, 0, 0);
        assert_eq!(
            activity_window(Some((first, last)), NOW),
            (first - 30 * SECONDS_PER_DAY, last + SECONDS_PER_DAY,),
        );
    }
    #[test]
    fn delete_all_scope_removes_only_listed_rows() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qwalletall".to_string(),
                wallet_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qunassignedall".to_string(),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let service = AddressService::connect(database.clone());
        let deleted = service
            .delete_addresses(&AddressBulkTarget::All {
                scope: AddressScopeFilter::Wallets,
            })
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(deleted, 1);
        assert!(address_repository::get_address(&database, "bc1qwalletall")
            .unwrap() // allow-unwrap: test setup.
            .is_none());
        assert!(
            address_repository::get_address(&database, "bc1qunassignedall")
                .unwrap() // allow-unwrap: test setup.
                .is_some()
        );
    }
    struct MockMempool {
        base_url: String,
        stats_requests: Arc<AtomicUsize>,
        txs_requested: Arc<AtomicBool>,
    }
    async fn mock_mempool_server() -> MockMempool {
        let stats_requests = Arc::new(AtomicUsize::new(0));
        let txs_requested = Arc::new(AtomicBool::new(false));
        let stats_counter = stats_requests.clone();
        let txs_flag = txs_requested.clone();
        let app = Router::new()
            .route(
                "/api/address/{address}",
                get(move |Path(address): Path<String>| {
                    let stats_counter = stats_counter.clone();
                    async move {
                        stats_counter.fetch_add(1, Ordering::SeqCst);
                        let chain_stats = json!({
                            "funded_txo_count": 1,
                            "funded_txo_sum": 150_000,
                            "spent_txo_count": 1,
                            "spent_txo_sum": 50_000,
                            "tx_count": 2
                        });
                        let mempool_stats = json!({
                            "funded_txo_count": 0,
                            "funded_txo_sum": 0,
                            "spent_txo_count": 0,
                            "spent_txo_sum": 0,
                            "tx_count": 0
                        });
                        Json(json!({
                            "address": address,
                            "chain_stats": chain_stats,
                            "mempool_stats": mempool_stats
                        }))
                    }
                }),
            )
            .route(
                "/api/address/{address}/txs",
                get(move || {
                    let txs_flag = txs_flag.clone();
                    async move {
                        txs_flag.store(true, Ordering::SeqCst);
                        Json(Value::Array(Vec::new()))
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); // allow-unwrap: test setup.
        let address = listener.local_addr().unwrap(); // allow-unwrap: test setup.
        tokio::spawn(async move {
            let _ = dioxus::server::axum::serve(listener, app).await;
        });
        MockMempool {
            base_url: format!("http://{address}"),
            stats_requests,
            txs_requested,
        }
    }
    fn service_with_mempool(database: Database, base_url: &str) -> AddressService {
        let config = MempoolConfig {
            hostname: base_url.trim_start_matches("http://").to_string(),
            network: Some("main".to_string()),
            protocol: Some("http".to_string()),
            timeout: Some(std::time::Duration::from_secs(5)),
            ..MempoolConfig::default()
        };
        AddressService {
            database,
            mempool: Mempool::new(config),
        }
    }
    #[tokio::test]
    async fn skip_indexing_import_stores_stats_without_fetching_transactions() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let mempool = mock_mempool_server().await;
        let service = service_with_mempool(database.clone(), &mempool.base_url);
        let address = "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq";
        let result = service
            .import_address_with_indexing(
                address,
                Some(" Cold storage "),
                None,
                Some(18),
                AddressIndexingMode::Skip,
            )
            .await
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(result.indexing, AddressIndexingMode::Skip);
        assert_eq!(result.sync_error, None);
        assert!(!result.address.tx_index_rate_limited);
        assert_eq!(result.address.description.as_deref(), Some("Cold storage"));
        assert_eq!(result.address.wallet_id, Some(18));
        assert_eq!(result.address.chain_funded_txo_sum, 150_000);
        assert_eq!(result.address.chain_spent_txo_sum, 50_000);
        assert_eq!(result.address.chain_tx_count, 2);
        assert_eq!(mempool.stats_requests.load(Ordering::SeqCst), 1);
        assert!(!mempool.txs_requested.load(Ordering::SeqCst));
        let stored = crate::data::repositories::transactions::sync_transactions(
            &database,
            address,
            &[],
            false,
        )
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(stored.stored, 0);
    }
    #[tokio::test]
    async fn duplicate_import_is_rejected_before_fetching_stats_or_mutating_the_row() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let mempool = mock_mempool_server().await;
        let service = service_with_mempool(database.clone(), &mempool.base_url);
        let address = "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq";
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: address.to_string(),
                description: Some("Existing".to_string()),
                chain_tx_count: 9,
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let result = service
            .import_address_with_indexing(
                address,
                Some("Replacement"),
                None,
                None,
                AddressIndexingMode::Skip,
            )
            .await;
        assert!(matches!(result, Err(AddressServiceError::AlreadyExists)));
        let stored = address_repository::get_address(&database, address)
            .unwrap() // allow-unwrap: test setup.
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(stored.description.as_deref(), Some("Existing"));
        assert_eq!(stored.chain_tx_count, 9);
        assert_eq!(mempool.stats_requests.load(Ordering::SeqCst), 0);
        assert!(!mempool.txs_requested.load(Ordering::SeqCst));
    }
    #[tokio::test]
    async fn create_only_store_rejects_repository_conflict_without_updating_the_row() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let mempool = mock_mempool_server().await;
        let service = service_with_mempool(database.clone(), &mempool.base_url);
        let address = "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq";
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: address.to_string(),
                description: Some("Existing".to_string()),
                chain_tx_count: 9,
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let result = service
            .import_address(address, Some("Replacement"), None, None)
            .await;
        assert!(matches!(result, Err(AddressServiceError::AlreadyExists)));
        let stored = address_repository::get_address(&database, address)
            .unwrap() // allow-unwrap: test setup.
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(stored.description.as_deref(), Some("Existing"));
        assert_eq!(stored.chain_tx_count, 9);
        assert_eq!(mempool.stats_requests.load(Ordering::SeqCst), 1);
    }
    #[tokio::test]
    async fn index_mode_import_runs_provider_sync_and_skip_mode_leaves_the_provider_flag_untouched()
    {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let mempool = mock_mempool_server().await;
        let service = service_with_mempool(database.clone(), &mempool.base_url);
        let existing = "bc1qexistingexchangeprovider";
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: existing.to_string(),
                exchange_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        address_repository::set_tx_index_rate_limited(&database, existing, true).unwrap(); // allow-unwrap: test setup.
        let address = "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq";
        let result = service
            .import_address_with_indexing(address, None, Some(1), None, AddressIndexingMode::Index)
            .await
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(result.indexing, AddressIndexingMode::Index);
        assert_eq!(result.sync_error, None);
        assert_eq!(mempool.stats_requests.load(Ordering::SeqCst), 1);
        assert!(!mempool.txs_requested.load(Ordering::SeqCst));
        let existing_after = address_repository::get_address(&database, existing)
            .unwrap() // allow-unwrap: test setup.
            .unwrap(); // allow-unwrap: test setup.
        assert!(!existing_after.tx_index_rate_limited);
        address_repository::set_tx_index_rate_limited(&database, existing, true).unwrap(); // allow-unwrap: test setup.
        let skipped = service
            .import_address_with_indexing(
                "1BoatSLRHtKNngkdXEeobR76b53LETtpyT",
                None,
                Some(1),
                None,
                AddressIndexingMode::Skip,
            )
            .await
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(skipped.indexing, AddressIndexingMode::Skip);
        assert_eq!(skipped.sync_error, None);
        let existing_after_skip = address_repository::get_address(&database, existing)
            .unwrap() // allow-unwrap: test setup.
            .unwrap(); // allow-unwrap: test setup.
        assert!(existing_after_skip.tx_index_rate_limited);
        assert!(!mempool.txs_requested.load(Ordering::SeqCst));
    }
    #[test]
    fn activity_window_clamps_at_now_and_falls_back_to_the_current_year() {
        let first = epoch_seconds(2026, 12, 1, 0, 0, 0);
        let last = epoch_seconds(2026, 12, 20, 0, 0, 0);
        assert_eq!(
            activity_window(Some((first, last)), NOW),
            (first - 30 * SECONDS_PER_DAY, NOW),
        );
        assert_eq!(
            activity_window(None, NOW),
            (epoch_seconds(2026, 1, 1, 0, 0, 0), NOW),
        );
        let future = epoch_seconds(2027, 2, 1, 0, 0, 0);
        assert_eq!(
            activity_window(Some((future, future)), NOW),
            (epoch_seconds(2026, 1, 1, 0, 0, 0), NOW),
        );
    }
}
