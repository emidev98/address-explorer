//! SQL access to the `addresses` table.
use super::exchanges as exchange_repository;
use super::placeholders;
use crate::data::{Database, DatabaseError};
use crate::domain::address::{
    AddressActivityDetail, AddressActivityPoint, AddressScopeFilter, StoredAddress,
};
use crate::domain::catalog::CatalogKind;
use crate::domain::table::SortDirection;
use rusqlite::{params, params_from_iter, OptionalExtension, TransactionBehavior};
/// Sortable columns of the addresses overview table: the fixed allowlist
/// the dynamic `ORDER BY` identifier is selected from. Client sort keys never reach SQL directly. The address
/// type is not sortable: it derives from the address string at the domain
/// boundary, not from a stored column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressSortColumn {
    /// Address string, API key `address`.
    Address,
    /// Description, API key `label`.
    Label,
    /// Confirmed transaction count, API key `txs`: on-chain for wallets and
    /// unclassified addresses, ledger deposits and withdrawals for exchanges.
    ConfirmedTxCount,
    /// Spendable balance in satoshis, API key `balance`.
    SpendableBalance,
    /// Balance value in the latest default-currency price, API key `price`.
    /// The displayed value is the spendable balance times one latest price
    /// shared by all rows, so ordering by the balance orders by the value
    /// exactly (a constant positive multiplier preserves order).
    CurrentPrice,
    /// Oldest stored confirmed transaction time, API key `first_tx`; the
    /// oldest ledger deposit or withdrawal for exchanges.
    FirstTxTime,
    /// Newest stored confirmed transaction time, API key `last_tx`; the
    /// newest ledger deposit or withdrawal for exchanges.
    LastTxTime,
    /// Owner scope (exchange, then wallet, then unclassified), API key
    /// `scope`.
    Scope,
}
impl AddressSortColumn {
    /// Parse the client-facing sort key; unknown keys are rejected by the
    /// caller at the service boundary.
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "address" => Some(Self::Address),
            "label" => Some(Self::Label),
            "txs" => Some(Self::ConfirmedTxCount),
            "balance" => Some(Self::SpendableBalance),
            "price" => Some(Self::CurrentPrice),
            "first_tx" => Some(Self::FirstTxTime),
            "last_tx" => Some(Self::LastTxTime),
            "scope" => Some(Self::Scope),
            _ => None,
        }
    }
    /// `ORDER BY` expression of the column. Balances and counts are stored
    /// integers and transaction times epoch seconds, so ordering follows the
    /// typed storage class, never formatted display strings.
    fn order_expression(self) -> &'static str {
        match self {
            Self::Address => "a.address",
            Self::Label => "a.description",
            Self::ConfirmedTxCount => "confirmed_tx_count",
            Self::SpendableBalance | Self::CurrentPrice => SPENDABLE_BALANCE_SATS,
            Self::FirstTxTime => "first_tx_time",
            Self::LastTxTime => "last_tx_time",
            Self::Scope => {
                "CASE WHEN a.exchange_id IS NOT NULL THEN 0 \
                 WHEN a.wallet_id IS NOT NULL THEN 1 ELSE 2 END"
            }
        }
    }
}
/// Sorting and scope filtering of a [`list_overview_rows`] call.
#[derive(Debug, Clone, Copy, Default)]
pub struct AddressOverviewFilter {
    /// Column of the [`AddressSortColumn`] allowlist and direction; `None`
    /// is the default order, spendable balance descending.
    pub sort: Option<(AddressSortColumn, SortDirection)>,
    /// Scope filter of the rows.
    pub scope: AddressScopeFilter,
}
/// Spendable balance expression shared by the overview listing, its balance
/// sorting, and the KPI totals.
///
/// Exchange-scoped addresses display their stored ledger balance. The
/// balance of a provider is kept on its alphabetically first address; the
/// other addresses of that provider store zero. The real on-chain statistics
/// remain untouched for the exchange page and reconciliation.
const SPENDABLE_BALANCE_SATS: &str =
    "CASE WHEN a.exchange_id IS NOT NULL THEN a.exchange_balance_sats \
     ELSE a.chain_funded_txo_sum - a.chain_spent_txo_sum END";
/// Deposit and withdrawal statistics of an exchange provider, grouped once so
/// the overview and its totals share exactly one definition.
///
/// The join is a `LEFT JOIN` so a provider without ledger operations still
/// lists with zero transactions and no timestamps. All accounts of the
/// provider contribute; ledger rows of accounts without a provider cannot be
/// attributed to an exchange row.
const EXCHANGE_LEDGER_STATS_JOIN: &str = "LEFT JOIN (
         SELECT acc.provider_id, COUNT(*) AS confirmed_tx_count,
                MIN(t.timestamp) AS first_tx_time, MAX(t.timestamp) AS last_tx_time
         FROM exchange_transactions t
         JOIN exchange_accounts acc ON acc.id = t.exchange_id
         WHERE t.tx_type IN ('deposit', 'withdrawal')
         GROUP BY acc.provider_id
     ) sx ON sx.provider_id = a.exchange_id";
/// One row of [`list_overview_rows`]: the stored address, the resolved
/// owner catalog names, its confirmed-transaction statistics (zero/none for
/// unsynced addresses), and its reported spendable balance (the stored
/// exchange ledger balance for exchange-scoped addresses). Wallet and
/// unclassified rows count their own confirmed on-chain transactions;
/// exchange rows aggregate their provider's ledger deposits and withdrawals
/// because only its balance anchor is listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressOverviewRow {
    pub entity: StoredAddress,
    pub exchange_name: Option<String>,
    pub wallet_name: Option<String>,
    pub exchange_color: Option<String>,
    pub wallet_color: Option<String>,
    pub confirmed_tx_count: i64,
    pub first_tx_time: Option<i64>,
    pub last_tx_time: Option<i64>,
    pub spendable_balance_sats: i64,
}
/// The `WHERE` fragment of the scope filter. This is a fixed allowlist
/// value, never client input, so it is safe to place in the query.
fn scope_fragment(scope: AddressScopeFilter) -> &'static str {
    match scope {
        AddressScopeFilter::All => "1 = 1",
        AddressScopeFilter::Wallets => "a.wallet_id IS NOT NULL",
        AddressScopeFilter::Exchanges => "a.exchange_id IS NOT NULL",
    }
}
/// The `WHERE` fragment of the activity queries: the listed addresses of the
/// scope. Exchange addresses without a ledger balance are never listed, so
/// their stored transactions do not contribute markers either.
fn activity_scope_fragment(scope: AddressScopeFilter) -> &'static str {
    match scope {
        AddressScopeFilter::All => "(a.exchange_id IS NULL OR a.exchange_balance_sats <> 0)",
        AddressScopeFilter::Wallets => "a.wallet_id IS NOT NULL",
        AddressScopeFilter::Exchanges => {
            "(a.exchange_id IS NOT NULL AND a.exchange_balance_sats <> 0)"
        }
    }
}
/// Providers that have at least one listed exchange address. Exchange
/// purchases belong to a provider, not to one address, so they join through
/// this set. It follows the same non-zero balance rule as the overview.
const LISTED_EXCHANGE_PROVIDERS: &str = "SELECT a.exchange_id FROM addresses a
     WHERE a.exchange_id IS NOT NULL AND a.exchange_balance_sats <> 0";
/// Oldest and newest matching activity event, in epoch seconds.
///
/// Confirmed on-chain transactions of the scoped addresses always count.
/// Exchange purchases count unless the scope is wallets-only. The returned
/// range anchors the chart window; the listing applies the same filters.
pub fn activity_time_range(
    database: &Database,
    scope: AddressScopeFilter,
) -> Result<Option<(i64, i64)>, DatabaseError> {
    let where_scope = activity_scope_fragment(scope);
    let mut sql = format!(
        "SELECT MIN(time), MAX(time) FROM (
             SELECT t.block_time AS time
             FROM transactions t
             JOIN addresses a ON a.address = t.address
             WHERE t.confirmed = 1 AND t.block_time IS NOT NULL
               AND ({where_scope})",
    );
    if scope != AddressScopeFilter::Wallets {
        sql.push_str(&format!(
            " UNION ALL
              SELECT t.timestamp AS time
              FROM exchange_transactions t
              JOIN exchange_accounts acc ON acc.id = t.exchange_id
              WHERE t.tx_type = 'buy'
                AND acc.provider_id IN ({LISTED_EXCHANGE_PROVIDERS})",
        ));
    }
    sql.push(')');
    let connection = database.connection()?;
    let (first, last) = connection.query_row(&sql, [], |row| {
        Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, Option<i64>>(1)?))
    })?;
    Ok(first.zip(last))
}
/// Matching activity events within the inclusive `[from_time, to_time]`
/// window, oldest first.
///
/// On-chain transactions are deduplicated by `txid`, because one transaction
/// can be stored under several addresses. A description is preferred over
/// the address for its label. Exchange purchases are the provider's buy
/// ledger rows and carry the amount in satoshis.
pub fn list_activity(
    database: &Database,
    scope: AddressScopeFilter,
    from_time: i64,
    to_time: i64,
) -> Result<Vec<AddressActivityPoint>, DatabaseError> {
    let where_scope = activity_scope_fragment(scope);
    let mut sql = format!(
        "SELECT time, detail_kind, address, description, provider, amount_sats FROM (
             SELECT MIN(t.block_time) AS time, 'onchain' AS detail_kind,
                    a.address, a.description,
                    NULL AS provider, NULL AS amount_sats
             FROM transactions t
             JOIN addresses a ON a.address = t.address
             WHERE t.confirmed = 1 AND t.block_time IS NOT NULL
               AND t.block_time >= ?1 AND t.block_time <= ?2
               AND ({where_scope})
             GROUP BY t.txid",
    );
    if scope != AddressScopeFilter::Wallets {
        sql.push_str(&format!(
            " UNION ALL
              SELECT t.timestamp, 'purchase', NULL, NULL,
                     COALESCE(p.name, acc.name), t.amount_sats
              FROM exchange_transactions t
              JOIN exchange_accounts acc ON acc.id = t.exchange_id
              LEFT JOIN exchanges_types p ON p.id = acc.provider_id
              WHERE t.tx_type = 'buy'
                AND t.timestamp >= ?1 AND t.timestamp <= ?2
                AND acc.provider_id IN ({LISTED_EXCHANGE_PROVIDERS})",
        ));
    }
    sql.push_str(") ORDER BY time, detail_kind");
    let connection = database.connection()?;
    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map(params![from_time, to_time], |row| {
        let time: i64 = row.get(0)?;
        let kind: String = row.get(1)?;
        let detail = if kind == "purchase" {
            AddressActivityDetail::ExchangePurchase {
                provider: row
                    .get::<_, Option<String>>(4)?
                    .unwrap_or_else(|| "Exchange".to_string()),
                amount_sats: row.get::<_, Option<i64>>(5)?.unwrap_or(0),
            }
        } else {
            AddressActivityDetail::OnChain {
                address: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                description: row.get(3)?,
            }
        };
        Ok(AddressActivityPoint { time, detail })
    })?;
    let mut points = Vec::new();
    for row in rows {
        points.push(row.map_err(|error| DatabaseError::new(error.to_string()))?);
    }
    Ok(points)
}
/// Read the addresses overview rows matching `filter`, sorted in the
/// backend. The confirmed-transaction statistics come from grouped
/// subqueries so sorting by them never leaves SQL; exchange rows use their
/// provider's ledger deposits and withdrawals.
pub fn list_overview_rows(
    database: &Database,
    filter: &AddressOverviewFilter,
) -> Result<Vec<AddressOverviewRow>, DatabaseError> {
    let where_scope = scope_fragment(filter.scope);
    let (column, direction) = filter
        .sort
        .map(|(column, direction)| (column.order_expression(), direction.as_sql()))
        .unwrap_or(("spendable_balance_sats", "DESC"));
    let sql = format!(
        "SELECT a.address,
                a.chain_funded_txo_count, a.chain_funded_txo_sum, a.chain_spent_txo_count,
                a.chain_spent_txo_sum, a.chain_tx_count,
                a.mempool_funded_txo_count, a.mempool_funded_txo_sum,
                a.mempool_spent_txo_count, a.mempool_spent_txo_sum, a.mempool_tx_count,
                a.description, a.exchange_id, a.wallet_id, a.tx_index_rate_limited,
                e.name, w.name, e.brand_color, w.brand_color,
                CASE WHEN a.exchange_id IS NOT NULL
                     THEN COALESCE(sx.confirmed_tx_count, 0)
                     ELSE COALESCE(s.confirmed_tx_count, 0) END AS confirmed_tx_count,
                CASE WHEN a.exchange_id IS NOT NULL
                     THEN sx.first_tx_time ELSE s.first_tx_time END AS first_tx_time,
                CASE WHEN a.exchange_id IS NOT NULL
                     THEN sx.last_tx_time ELSE s.last_tx_time END AS last_tx_time,
                {SPENDABLE_BALANCE_SATS} AS spendable_balance_sats
         FROM addresses a
         LEFT JOIN exchanges_types e ON e.id = a.exchange_id
         LEFT JOIN wallets_types w ON w.id = a.wallet_id
         LEFT JOIN (
             SELECT address, COUNT(*) AS confirmed_tx_count,
                    MIN(block_time) AS first_tx_time, MAX(block_time) AS last_tx_time
             FROM transactions WHERE confirmed = 1 GROUP BY address
         ) s ON s.address = a.address
         {EXCHANGE_LEDGER_STATS_JOIN}
         WHERE {where_scope}
         ORDER BY {column} {direction}, a.address {direction}",
    );
    let connection = database.connection()?;
    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map([], |row| {
        Ok(AddressOverviewRow {
            entity: entity_from_row(0, 11, row)?,
            exchange_name: row.get(15)?,
            wallet_name: row.get(16)?,
            exchange_color: row.get(17)?,
            wallet_color: row.get(18)?,
            confirmed_tx_count: row.get(19)?,
            first_tx_time: row.get(20)?,
            last_tx_time: row.get(21)?,
            spendable_balance_sats: row.get(22)?,
        })
    })?;
    let mut values = Vec::new();
    for value in rows {
        values.push(value.map_err(|err| DatabaseError::new(err.to_string()))?);
    }
    Ok(values)
}
/// KPI totals of the address population selected by `scope`: the listed
/// address count, its transaction count, and its total spendable balance in
/// satoshis.
///
/// The totals follow the same population and definitions as
/// [`list_overview_rows`], so the cards track the table's scope filter. Wallet
/// and unclassified addresses count their confirmed on-chain transactions;
/// an exchange balance anchor counts its provider's ledger deposits and
/// withdrawals once. The address count excludes exchange-scoped addresses
/// without a stored ledger balance, which the overview never lists, so their
/// ledger operations are not counted either. Exchange-scoped addresses
/// contribute their stored ledger balance (see [`SPENDABLE_BALANCE_SATS`]).
pub fn overview_totals(
    database: &Database,
    scope: AddressScopeFilter,
) -> Result<(i64, i64, i64), DatabaseError> {
    let where_scope = scope_fragment(scope);
    let sql = format!(
        "SELECT COUNT(*),
                COALESCE(SUM(CASE WHEN a.exchange_id IS NOT NULL
                                  THEN COALESCE(sx.confirmed_tx_count, 0)
                                  ELSE COALESCE(s.confirmed_tx_count, 0) END), 0),
                COALESCE(SUM({SPENDABLE_BALANCE_SATS}), 0)
         FROM addresses a
         LEFT JOIN (
             SELECT address, COUNT(*) AS confirmed_tx_count
             FROM transactions WHERE confirmed = 1 GROUP BY address
         ) s ON s.address = a.address
         {EXCHANGE_LEDGER_STATS_JOIN}
         WHERE (a.exchange_id IS NULL OR a.exchange_balance_sats <> 0)
           AND ({where_scope})",
    );
    let connection = database.connection()?;
    connection
        .query_row(&sql, [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map_err(Into::into)
}
/// Insert an unclassified address only when it is not stored yet.
///
/// Unlike [`insert_address`], this never touches statistics, balance, or the
/// owner of an existing row. Returns whether a row was inserted.
pub fn insert_address_if_missing(
    database: &Database,
    address: &str,
) -> Result<bool, DatabaseError> {
    let connection = database.connection()?;
    let inserted = connection.execute(
        "INSERT INTO addresses (
            address, chain_funded_txo_count, chain_funded_txo_sum,
            chain_spent_txo_count, chain_spent_txo_sum, chain_tx_count,
            mempool_funded_txo_count, mempool_funded_txo_sum,
            mempool_spent_txo_count, mempool_spent_txo_sum, mempool_tx_count
        ) VALUES (?1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0)
        ON CONFLICT(address) DO NOTHING",
        [address],
    )?;
    Ok(inserted == 1)
}
/// Update the description and owner classification of a stored address.
/// Both owner ids are written as given (either may clear the previous
/// classification); the either-or invariant stays enforced by the migration
/// 0010_addresses.sql triggers. Changing the owner to an exchange (including
/// switching between exchange providers) deletes the address's previously
/// indexed on-chain transactions in the same transaction, because exchange
/// addresses must only keep the transactions related to the other declared
/// addresses. The reverse search rebuilds that relation set. Returns whether
/// the address exists.
pub fn update_address_details(
    database: &Database,
    address: &str,
    description: Option<&str>,
    exchange_id: Option<i64>,
    wallet_id: Option<i64>,
) -> Result<bool, DatabaseError> {
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let previous_exchange: Option<i64> = transaction
        .query_row(
            "SELECT exchange_id FROM addresses WHERE address = ?1",
            [address],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let updated = transaction.execute(
        "UPDATE addresses
         SET description = ?2, exchange_id = ?3, wallet_id = ?4
         WHERE address = ?1",
        params![address, description, exchange_id, wallet_id],
    )?;
    if updated == 1 {
        if exchange_id.is_some() {
            transaction.execute(
                "UPDATE addresses SET tx_index_rate_limited = 0 WHERE address = ?1",
                [address],
            )?;
            if exchange_id != previous_exchange {
                transaction.execute("DELETE FROM transactions WHERE address = ?1", [address])?;
            }
        }
        if let Some(previous) = previous_exchange {
            exchange_repository::refresh_provider_balance_tx(&transaction, previous)?;
        }
        if let Some(current) = exchange_id {
            exchange_repository::refresh_provider_balance_tx(&transaction, current)?;
        }
    }
    transaction.commit()?;
    Ok(updated == 1)
}
/// Delete the given addresses in one transaction.
///
/// Every affected exchange provider balance is refreshed once after the
/// rows and their cascaded transactions are gone. Returns the number of
/// deleted address rows.
pub fn delete_addresses(database: &Database, addresses: &[String]) -> Result<usize, DatabaseError> {
    if addresses.is_empty() {
        return Ok(0);
    }
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let placeholders = placeholders(addresses.len());
    let exchange_ids = {
        let mut statement = transaction.prepare(&format!(
            "SELECT DISTINCT exchange_id FROM addresses
             WHERE address IN ({placeholders}) AND exchange_id IS NOT NULL",
        ))?;
        let rows = statement.query_map(params_from_iter(addresses.iter()), |row| {
            row.get::<_, i64>(0)
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let deleted = transaction.execute(
        &format!("DELETE FROM addresses WHERE address IN ({placeholders})"),
        params_from_iter(addresses.iter()),
    )?;
    for exchange_id in exchange_ids {
        exchange_repository::refresh_provider_balance_tx(&transaction, exchange_id)?;
    }
    transaction.commit()?;
    Ok(deleted)
}
/// Insert or refresh an address and, when provided, its classification.
///
/// The mempool statistics are always refreshed. The description is kept
/// on conflict when the incoming row omits it. For the owner reference,
/// an incoming exchange or wallet id replaces the previous classification
/// entirely (so switching from wallet to exchange clears the wallet), and
/// an incoming row without either id leaves the stored owner untouched.
/// This also matches the either-or invariant enforced by the migration
/// 0010_addresses.sql triggers.
///
/// `tx_index_rate_limited` is deliberately not written here: new rows take
/// the schema default, and a stats refresh must never clear the marker of
/// an interrupted indexing walk. Only
/// [`set_tx_index_rate_limited`] changes it.
#[allow(dead_code)] // Retained for callers that intentionally refresh an address.
pub fn insert_address(database: &Database, value: &StoredAddress) -> Result<(), DatabaseError> {
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let previous: Option<Option<i64>> = transaction
        .query_row(
            "SELECT exchange_id FROM addresses WHERE address = ?1",
            [&value.address],
            |row| row.get(0),
        )
        .optional()?;
    let existed = previous.is_some();
    let previous_exchange = previous.flatten();
    transaction.execute(
        "INSERT INTO addresses (
            address, description, exchange_id, wallet_id,
            chain_funded_txo_count, chain_funded_txo_sum, chain_spent_txo_count,
            chain_spent_txo_sum, chain_tx_count,
            mempool_funded_txo_count, mempool_funded_txo_sum, mempool_spent_txo_count,
            mempool_spent_txo_sum, mempool_tx_count
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
        ON CONFLICT(address) DO UPDATE SET
            description = COALESCE(excluded.description, addresses.description),
            exchange_id = COALESCE(
                excluded.exchange_id,
                CASE WHEN excluded.wallet_id IS NOT NULL
                    THEN NULL ELSE addresses.exchange_id END),
            wallet_id = COALESCE(
                excluded.wallet_id,
                CASE WHEN excluded.exchange_id IS NOT NULL
                    THEN NULL ELSE addresses.wallet_id END),
            chain_funded_txo_count = excluded.chain_funded_txo_count,
            chain_funded_txo_sum = excluded.chain_funded_txo_sum,
            chain_spent_txo_count = excluded.chain_spent_txo_count,
            chain_spent_txo_sum = excluded.chain_spent_txo_sum,
            chain_tx_count = excluded.chain_tx_count,
            mempool_funded_txo_count = excluded.mempool_funded_txo_count,
            mempool_funded_txo_sum = excluded.mempool_funded_txo_sum,
            mempool_spent_txo_count = excluded.mempool_spent_txo_count,
            mempool_spent_txo_sum = excluded.mempool_spent_txo_sum,
            mempool_tx_count = excluded.mempool_tx_count",
        params![
            value.address,
            value.description,
            value.exchange_id,
            value.wallet_id,
            value.chain_funded_txo_count,
            value.chain_funded_txo_sum,
            value.chain_spent_txo_count,
            value.chain_spent_txo_sum,
            value.chain_tx_count,
            value.mempool_funded_txo_count,
            value.mempool_funded_txo_sum,
            value.mempool_spent_txo_count,
            value.mempool_spent_txo_sum,
            value.mempool_tx_count,
        ],
    )?;
    let owner_changed =
        !existed || value.wallet_id.is_some() || value.exchange_id != previous_exchange;
    if owner_changed {
        if let Some(previous) = previous_exchange {
            exchange_repository::refresh_provider_balance_tx(&transaction, previous)?;
        }
        if let Some(current) = value.exchange_id {
            exchange_repository::refresh_provider_balance_tx(&transaction, current)?;
        }
    }
    transaction.commit()?;
    Ok(())
}
/// Insert a new address without updating a row that already exists.
///
/// Used by create-only imports so a concurrent save that passes an earlier
/// existence check still cannot refresh statistics, description, or owner.
/// `tx_index_rate_limited` stays at the schema default, like
/// [`insert_address`]. On a successful insert with an exchange owner, the
/// provider ledger balance is refreshed in the same transaction.
pub fn insert_address_if_new(
    database: &Database,
    value: &StoredAddress,
) -> Result<bool, DatabaseError> {
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let inserted = transaction.execute(
        "INSERT INTO addresses (
            address, description, exchange_id, wallet_id,
            chain_funded_txo_count, chain_funded_txo_sum, chain_spent_txo_count,
            chain_spent_txo_sum, chain_tx_count,
            mempool_funded_txo_count, mempool_funded_txo_sum, mempool_spent_txo_count,
            mempool_spent_txo_sum, mempool_tx_count
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
        ON CONFLICT(address) DO NOTHING",
        params![
            value.address,
            value.description,
            value.exchange_id,
            value.wallet_id,
            value.chain_funded_txo_count,
            value.chain_funded_txo_sum,
            value.chain_spent_txo_count,
            value.chain_spent_txo_sum,
            value.chain_tx_count,
            value.mempool_funded_txo_count,
            value.mempool_funded_txo_sum,
            value.mempool_spent_txo_count,
            value.mempool_spent_txo_sum,
            value.mempool_tx_count,
        ],
    )?;
    if inserted == 1 {
        if let Some(exchange_id) = value.exchange_id {
            exchange_repository::refresh_provider_balance_tx(&transaction, exchange_id)?;
        }
    }
    transaction.commit()?;
    Ok(inserted == 1)
}
/// Shared row mapping for the entity list and the joined item list.
///
/// `entity_first` is the column index of `address`; `description_first`
/// the index of the first classification column, with
/// `tx_index_rate_limited` right after the owner ids. Both callers must
/// keep their column lists aligned with these offsets.
fn entity_from_row(
    entity_first: usize,
    description_first: usize,
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<StoredAddress> {
    Ok(StoredAddress {
        address: row.get(entity_first)?,
        description: row.get(description_first)?,
        exchange_id: row.get(description_first + 1)?,
        wallet_id: row.get(description_first + 2)?,
        tx_index_rate_limited: row.get(description_first + 3)?,
        chain_funded_txo_count: row.get(entity_first + 1)?,
        chain_funded_txo_sum: row.get(entity_first + 2)?,
        chain_spent_txo_count: row.get(entity_first + 3)?,
        chain_spent_txo_sum: row.get(entity_first + 4)?,
        chain_tx_count: row.get(entity_first + 5)?,
        mempool_funded_txo_count: row.get(entity_first + 6)?,
        mempool_funded_txo_sum: row.get(entity_first + 7)?,
        mempool_spent_txo_count: row.get(entity_first + 8)?,
        mempool_spent_txo_sum: row.get(entity_first + 9)?,
        mempool_tx_count: row.get(entity_first + 10)?,
    })
}
pub fn get_address(
    database: &Database,
    address: &str,
) -> Result<Option<StoredAddress>, DatabaseError> {
    let connection = database.connection()?;
    connection
        .query_row(
            "SELECT a.address,
                a.chain_funded_txo_count, a.chain_funded_txo_sum, a.chain_spent_txo_count,
                a.chain_spent_txo_sum, a.chain_tx_count,
                a.mempool_funded_txo_count, a.mempool_funded_txo_sum,
                a.mempool_spent_txo_count, a.mempool_spent_txo_sum, a.mempool_tx_count,
                a.description, a.exchange_id, a.wallet_id, a.tx_index_rate_limited
             FROM addresses a WHERE a.address = ?1",
            [address],
            |row| entity_from_row(0, 11, row),
        )
        .optional()
        .map_err(Into::into)
}
pub fn list_provider_addresses(
    database: &Database,
    kind: CatalogKind,
    provider_id: i64,
) -> Result<Vec<StoredAddress>, DatabaseError> {
    let sql = match kind {
        CatalogKind::Exchange => {
            "SELECT a.address,
                a.chain_funded_txo_count, a.chain_funded_txo_sum, a.chain_spent_txo_count,
                a.chain_spent_txo_sum, a.chain_tx_count,
                a.mempool_funded_txo_count, a.mempool_funded_txo_sum,
                a.mempool_spent_txo_count, a.mempool_spent_txo_sum, a.mempool_tx_count,
                a.description, a.exchange_id, a.wallet_id, a.tx_index_rate_limited
             FROM addresses a WHERE a.exchange_id = ?1 ORDER BY a.address ASC"
        }
        CatalogKind::Wallet => {
            "SELECT a.address,
                a.chain_funded_txo_count, a.chain_funded_txo_sum, a.chain_spent_txo_count,
                a.chain_spent_txo_sum, a.chain_tx_count,
                a.mempool_funded_txo_count, a.mempool_funded_txo_sum,
                a.mempool_spent_txo_count, a.mempool_spent_txo_sum, a.mempool_tx_count,
                a.description, a.exchange_id, a.wallet_id, a.tx_index_rate_limited
             FROM addresses a WHERE a.wallet_id = ?1 ORDER BY a.address ASC"
        }
    };
    let connection = database.connection()?;
    let mut statement = connection.prepare(sql)?;
    let rows = statement.query_map([provider_id], |row| entity_from_row(0, 11, row))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}
/// Mark whether transaction indexing of the address stopped on a mempool
/// rate limit. Set by the sync workflow when a walk is interrupted, cleared
/// when a walk completes.
pub fn set_tx_index_rate_limited(
    database: &Database,
    address: &str,
    rate_limited: bool,
) -> Result<(), DatabaseError> {
    let connection = database.connection()?;
    connection.execute(
        "UPDATE addresses SET tx_index_rate_limited = ?2 WHERE address = ?1",
        params![address, rate_limited],
    )?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::address::StoredAddress;
    fn address(address: &str) -> StoredAddress {
        StoredAddress {
            address: address.to_string(),
            ..StoredAddress::default()
        }
    }
    #[test]
    fn batch_delete_removes_all_selected_addresses() {
        let database = Database::open_in_memory().unwrap();
        for value in ["bc1qa", "bc1qb", "bc1qc"] {
            insert_address(&database, &address(value)).unwrap();
        }
        let deleted =
            delete_addresses(&database, &["bc1qa".to_string(), "bc1qc".to_string()]).unwrap();
        assert_eq!(deleted, 2);
        assert!(get_address(&database, "bc1qa").unwrap().is_none());
        assert!(get_address(&database, "bc1qb").unwrap().is_some());
        assert!(get_address(&database, "bc1qc").unwrap().is_none());
    }
    #[test]
    fn classification_round_trips_through_insert_and_get() {
        let database = Database::open_in_memory().unwrap();
        let mut exchange = address("bc1qexchange");
        exchange.description = Some("Binance hot wallet 3".to_string());
        exchange.exchange_id = Some(1);
        insert_address(&database, &exchange).unwrap();
        let mut wallet = address("bc1qwallet");
        wallet.description = Some("Cold storage".to_string());
        wallet.wallet_id = Some(2);
        insert_address(&database, &wallet).unwrap();
        let stored = get_address(&database, "bc1qexchange").unwrap().unwrap();
        assert_eq!(stored.description.as_deref(), Some("Binance hot wallet 3"));
        assert_eq!(stored.exchange_id, Some(1));
        assert_eq!(stored.wallet_id, None);
    }
    #[test]
    fn provider_addresses_are_complete_ordered_and_isolated_by_kind(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let database = Database::open_in_memory()?;
        let mut exchange_b = address("bc1qexchange-b");
        exchange_b.exchange_id = Some(1);
        exchange_b.description = Some("Zero balance".to_string());
        let mut exchange_a = address("bc1qexchange-a");
        exchange_a.exchange_id = Some(1);
        let mut other_exchange = address("bc1qexchange-other");
        other_exchange.exchange_id = Some(2);
        let mut wallet_a = address("bc1qwallet-a");
        wallet_a.wallet_id = Some(1);
        let mut wallet_b = address("bc1qwallet-b");
        wallet_b.wallet_id = Some(1);
        let mut other_wallet = address("bc1qwallet-other");
        other_wallet.wallet_id = Some(2);
        let unclassified = address("bc1qunclassified");
        for row in [
            &exchange_b,
            &exchange_a,
            &other_exchange,
            &wallet_a,
            &wallet_b,
            &other_wallet,
            &unclassified,
        ] {
            insert_address(&database, row)?;
        }
        let exchange_rows = list_provider_addresses(&database, CatalogKind::Exchange, 1)?;
        assert_eq!(
            exchange_rows
                .iter()
                .map(|row| row.address.as_str())
                .collect::<Vec<_>>(),
            ["bc1qexchange-a", "bc1qexchange-b"]
        );
        assert_eq!(
            exchange_rows[1].description.as_deref(),
            Some("Zero balance")
        );
        assert_eq!(exchange_rows[1].chain_funded_txo_sum, 0);
        let other_exchange_rows = list_provider_addresses(&database, CatalogKind::Exchange, 2)?;
        assert_eq!(
            other_exchange_rows
                .iter()
                .map(|row| row.address.as_str())
                .collect::<Vec<_>>(),
            ["bc1qexchange-other"]
        );
        let wallet_rows = list_provider_addresses(&database, CatalogKind::Wallet, 1)?;
        assert_eq!(
            wallet_rows
                .iter()
                .map(|row| row.address.as_str())
                .collect::<Vec<_>>(),
            ["bc1qwallet-a", "bc1qwallet-b"]
        );
        let other_wallet_rows = list_provider_addresses(&database, CatalogKind::Wallet, 2)?;
        assert_eq!(
            other_wallet_rows
                .iter()
                .map(|row| row.address.as_str())
                .collect::<Vec<_>>(),
            ["bc1qwallet-other"]
        );
        assert!(list_provider_addresses(&database, CatalogKind::Exchange, 3)?.is_empty());
        assert!(list_provider_addresses(&database, CatalogKind::Wallet, 3)?.is_empty());
        Ok(())
    }
    #[test]
    fn insert_if_missing_keeps_existing_stats_and_owner() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let mut stored = address("bc1qexisting");
        stored.exchange_id = Some(1);
        stored.description = Some("Existing".to_string());
        stored.chain_tx_count = 7;
        stored.chain_funded_txo_sum = 1_000;
        insert_address(&database, &stored).unwrap(); // allow-unwrap: test setup.
        assert!(!insert_address_if_missing(&database, "bc1qexisting").unwrap()); // allow-unwrap: test setup.
        let unchanged = get_address(&database, "bc1qexisting").unwrap().unwrap(); // allow-unwrap: test setup.
        assert_eq!(unchanged.exchange_id, Some(1));
        assert_eq!(unchanged.description.as_deref(), Some("Existing"));
        assert_eq!(unchanged.chain_tx_count, 7);
        assert_eq!(unchanged.chain_funded_txo_sum, 1_000);
        assert!(insert_address_if_missing(&database, "bc1qnew").unwrap()); // allow-unwrap: test setup.
        assert!(get_address(&database, "bc1qnew").unwrap().is_some()); // allow-unwrap: test setup.
    }
    #[test]
    fn create_only_insert_stores_full_row_and_refreshes_exchange_balance() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        exchange_account(&database, 1);
        ledger_buy(&database, 1, 300);
        let mut value = address("bc1qnew");
        value.description = Some("Cold storage".to_string());
        value.exchange_id = Some(1);
        value.chain_funded_txo_sum = 1_500;
        value.chain_tx_count = 3;
        assert!(insert_address_if_new(&database, &value).unwrap()); // allow-unwrap: test setup.
        let stored = get_address(&database, "bc1qnew")
            .unwrap() // allow-unwrap: test setup.
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(stored.description.as_deref(), Some("Cold storage"));
        assert_eq!(stored.exchange_id, Some(1));
        assert_eq!(stored.chain_funded_txo_sum, 1_500);
        assert_eq!(stored.chain_tx_count, 3);
        assert!(!stored.tx_index_rate_limited);
        let balance: i64 = database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .query_row(
                "SELECT exchange_balance_sats FROM addresses WHERE address = ?1",
                ["bc1qnew"],
                |row| row.get(0),
            )
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(balance, 10_000);
    }
    #[test]
    fn create_only_insert_rejects_conflict_without_mutating_row_or_balance() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        exchange_account(&database, 1);
        ledger_buy(&database, 1, 300);
        let mut existing = address("bc1qexisting");
        existing.description = Some("Existing".to_string());
        existing.exchange_id = Some(1);
        existing.chain_funded_txo_sum = 1_000;
        existing.chain_tx_count = 7;
        assert!(insert_address_if_new(&database, &existing).unwrap()); // allow-unwrap: test setup.
        ledger_buy(&database, 1, 400);
        let mut replacement = address("bc1qexisting");
        replacement.description = Some("Replacement".to_string());
        replacement.exchange_id = Some(1);
        replacement.chain_funded_txo_sum = 9_999;
        replacement.chain_tx_count = 99;
        assert!(!insert_address_if_new(&database, &replacement).unwrap()); // allow-unwrap: test setup.
        let stored = get_address(&database, "bc1qexisting")
            .unwrap() // allow-unwrap: test setup.
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(stored.description.as_deref(), Some("Existing"));
        assert_eq!(stored.exchange_id, Some(1));
        assert_eq!(stored.chain_funded_txo_sum, 1_000);
        assert_eq!(stored.chain_tx_count, 7);
        let balance: i64 = database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .query_row(
                "SELECT exchange_balance_sats FROM addresses WHERE address = ?1",
                ["bc1qexisting"],
                |row| row.get(0),
            )
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(balance, 10_000);
    }
    #[test]
    fn rate_limited_marker_round_trips_and_survives_stats_refreshes() {
        let database = Database::open_in_memory().unwrap();
        insert_address(&database, &address("bc1qflagged")).unwrap();
        let stored = get_address(&database, "bc1qflagged").unwrap().unwrap();
        assert!(!stored.tx_index_rate_limited);
        set_tx_index_rate_limited(&database, "bc1qflagged", true).unwrap();
        let stored = get_address(&database, "bc1qflagged").unwrap().unwrap();
        assert!(stored.tx_index_rate_limited);
        let mut stats_only = address("bc1qflagged");
        stats_only.chain_tx_count = 9;
        insert_address(&database, &stats_only).unwrap();
        let stored = get_address(&database, "bc1qflagged").unwrap().unwrap();
        assert!(stored.tx_index_rate_limited);
        set_tx_index_rate_limited(&database, "bc1qflagged", false).unwrap();
        let stored = get_address(&database, "bc1qflagged").unwrap().unwrap();
        assert!(!stored.tx_index_rate_limited);
    }
    #[test]
    fn refreshing_stats_preserves_description_and_owner() {
        let database = Database::open_in_memory().unwrap();
        let mut classified = address("bc1qclassified");
        classified.description = Some("Savings".to_string());
        classified.wallet_id = Some(1);
        classified.chain_tx_count = 5;
        insert_address(&database, &classified).unwrap();
        let mut stats_only = address("bc1qclassified");
        stats_only.chain_tx_count = 8;
        insert_address(&database, &stats_only).unwrap();
        let stored = get_address(&database, "bc1qclassified").unwrap().unwrap();
        assert_eq!(stored.description.as_deref(), Some("Savings"));
        assert_eq!(stored.wallet_id, Some(1));
        assert_eq!(stored.exchange_id, None);
        assert_eq!(stored.chain_tx_count, 8);
    }
    #[test]
    fn reimport_with_new_owner_overrides_the_previous_owner() {
        let database = Database::open_in_memory().unwrap();
        let mut wallet = address("bc1qrecast");
        wallet.description = Some("First tag".to_string());
        wallet.wallet_id = Some(1);
        insert_address(&database, &wallet).unwrap();
        let mut exchange = address("bc1qrecast");
        exchange.description = Some("Second tag".to_string());
        exchange.exchange_id = Some(2);
        insert_address(&database, &exchange).unwrap();
        let stored = get_address(&database, "bc1qrecast").unwrap().unwrap();
        assert_eq!(stored.description.as_deref(), Some("Second tag"));
        assert_eq!(stored.exchange_id, Some(2));
        assert_eq!(stored.wallet_id, None);
    }
    #[test]
    fn owner_ids_must_exist_and_must_not_conflict() {
        let database = Database::open_in_memory().unwrap();
        let mut both = address("bc1qboth");
        both.exchange_id = Some(1);
        both.wallet_id = Some(2);
        assert!(insert_address(&database, &both).is_err());
        let mut unknown = address("bc1qunknown");
        unknown.exchange_id = Some(999);
        assert!(insert_address(&database, &unknown).is_err());
    }
    /// Insert one address with a balance and a classification.
    fn overview_address(
        database: &Database,
        address_str: &str,
        balance_sats: i64,
        description: Option<&str>,
        exchange_id: Option<i64>,
        wallet_id: Option<i64>,
    ) {
        let mut entity = address(address_str);
        entity.chain_funded_txo_sum = balance_sats;
        entity.description = description.map(str::to_string);
        entity.exchange_id = exchange_id;
        entity.wallet_id = wallet_id;
        insert_address(database, &entity).unwrap();
    }
    /// Store one confirmed transaction for the address at `block_time`.
    fn confirmed_tx(database: &Database, address: &str, txid: &str, block_time: i64) {
        let connection = database.connection().unwrap();
        connection
            .execute(
                "INSERT INTO transactions (
                    txid, address, version, locktime, size, weight, fee,
                    confirmed, block_time
                 ) VALUES (?1, ?2, 2, 0, 100, 400, 1000, 1, ?3)",
                params![txid, address, block_time],
            )
            .unwrap();
    }
    fn exchange_account(database: &Database, id: i64) {
        database
            .connection()
            .unwrap_or_else(|error| panic!("{error}"))
            .execute(
                "INSERT INTO exchange_accounts (
                    id, name, provider_id, created_at, last_modified_at
                 ) VALUES (?1, 'Main', 1, 0, 0)",
                [id],
            )
            .unwrap_or_else(|error| panic!("{error}"));
    }
    fn ledger_buy(database: &Database, exchange_id: i64, timestamp: i64) {
        database
            .connection()
            .unwrap_or_else(|error| panic!("{error}"))
            .execute(
                "INSERT INTO exchange_transactions (
                    exchange_id, fingerprint, timestamp, tx_type, amount_sats,
                    currency, raw_data, match_state, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, 'buy', 10_000, 'BTC', '{}', 'unmatched', 0, 0)",
                params![exchange_id, format!("buy-{timestamp}"), timestamp],
            )
            .unwrap_or_else(|error| panic!("{error}"));
    }
    fn activity_database() -> Database {
        let database = Database::open_in_memory().unwrap_or_else(|error| panic!("{error}"));
        overview_address(&database, "bc1qwallet", 100, Some("Savings"), None, Some(1));
        overview_address(&database, "bc1qexchange", 100, None, Some(1), None);
        overview_address(&database, "bc1qzeroexchange", 0, None, Some(1), None);
        database
            .connection()
            .unwrap_or_else(|error| panic!("{error}"))
            .execute(
                "UPDATE addresses SET exchange_balance_sats = 100 WHERE address = 'bc1qexchange'",
                [],
            )
            .unwrap_or_else(|error| panic!("{error}"));
        exchange_account(&database, 1);
        confirmed_tx(&database, "bc1qwallet", "tx-wallet", 50);
        confirmed_tx(&database, "bc1qwallet", "tx-shared", 100);
        confirmed_tx(&database, "bc1qexchange", "tx-shared", 100);
        confirmed_tx(&database, "bc1qexchange", "tx-exchange", 200);
        confirmed_tx(&database, "bc1qzeroexchange", "tx-zero", 75);
        ledger_buy(&database, 1, 300);
        database
    }
    fn onchain_count(points: &[AddressActivityPoint]) -> usize {
        points
            .iter()
            .filter(|point| matches!(point.detail, AddressActivityDetail::OnChain { .. }))
            .count()
    }
    fn count(database: &Database, table: &str) -> i64 {
        database
            .connection()
            .unwrap()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    }
    #[test]
    fn activity_range_and_listing_follow_the_scope_and_dedupe_txids() {
        let database = activity_database();
        assert_eq!(
            activity_time_range(&database, AddressScopeFilter::All).unwrap_or(None),
            Some((50, 300)),
        );
        assert_eq!(
            activity_time_range(&database, AddressScopeFilter::Wallets).unwrap_or(None),
            Some((50, 100)),
        );
        assert_eq!(
            activity_time_range(&database, AddressScopeFilter::Exchanges).unwrap_or(None),
            Some((100, 300)),
        );

        let all = list_activity(&database, AddressScopeFilter::All, 0, 1_000).unwrap_or_default();
        assert_eq!(onchain_count(&all), 3);
        assert_eq!(all.len(), 4);
        assert!(!all.iter().any(|point| point.time == 75));
        let Some(last) = all.last() else {
            panic!("last activity");
        };
        assert_eq!(last.time, 300);
        assert!(matches!(
            &last.detail,
            AddressActivityDetail::ExchangePurchase { provider, amount_sats }
                if provider == "Binance" && *amount_sats == 10_000
        ));

        let wallets =
            list_activity(&database, AddressScopeFilter::Wallets, 0, 1_000).unwrap_or_default();
        assert_eq!(wallets.len(), 2);
        assert!(wallets
            .iter()
            .all(|point| matches!(point.detail, AddressActivityDetail::OnChain { .. })));

        let exchanges =
            list_activity(&database, AddressScopeFilter::Exchanges, 0, 1_000).unwrap_or_default();
        assert_eq!(exchanges.len(), 3);
        assert_eq!(onchain_count(&exchanges), 2);
        assert!(exchanges.iter().all(|point| point.time >= 100));

        let bounded =
            list_activity(&database, AddressScopeFilter::All, 150, 250).unwrap_or_default();
        assert_eq!(bounded.len(), 1);
        assert_eq!(bounded[0].time, 200);
        assert!(matches!(
            &bounded[0].detail,
            AddressActivityDetail::OnChain { address, description: None }
                if address == "bc1qexchange"
        ));
        assert!(matches!(
            &wallets[1].detail,
            AddressActivityDetail::OnChain { description: Some(value), .. }
                if value == "Savings"
        ));

        database
            .connection()
            .unwrap_or_else(|error| panic!("{error}"))
            .execute(
                "INSERT INTO transactions (
                    txid, address, version, locktime, size, weight, fee,
                    confirmed, block_time
                 ) VALUES ('tx-pending', 'bc1qwallet', 2, 0, 100, 400, 1000, 0, 400)",
                [],
            )
            .unwrap_or_else(|error| panic!("{error}"));
        let pending =
            list_activity(&database, AddressScopeFilter::Wallets, 400, 500).unwrap_or_default();
        assert!(pending.is_empty());
    }
    #[test]
    fn sort_keys_parse_from_the_client_facing_allowlist() {
        assert_eq!(
            AddressSortColumn::from_key("address"),
            Some(AddressSortColumn::Address),
        );
        assert_eq!(
            AddressSortColumn::from_key("label"),
            Some(AddressSortColumn::Label)
        );
        assert_eq!(
            AddressSortColumn::from_key("txs"),
            Some(AddressSortColumn::ConfirmedTxCount),
        );
        assert_eq!(
            AddressSortColumn::from_key("balance"),
            Some(AddressSortColumn::SpendableBalance),
        );
        assert_eq!(
            AddressSortColumn::from_key("price"),
            Some(AddressSortColumn::CurrentPrice),
        );
        assert_eq!(
            AddressSortColumn::from_key("first_tx"),
            Some(AddressSortColumn::FirstTxTime),
        );
        assert_eq!(
            AddressSortColumn::from_key("last_tx"),
            Some(AddressSortColumn::LastTxTime),
        );
        assert_eq!(
            AddressSortColumn::from_key("scope"),
            Some(AddressSortColumn::Scope)
        );
        assert_eq!(AddressSortColumn::from_key("type"), None);
        assert_eq!(AddressSortColumn::from_key("address; DROP TABLE"), None);
    }
    #[test]
    fn overview_rows_sort_in_the_backend_with_stats_and_a_deterministic_key() {
        let database = Database::open_in_memory().unwrap();
        overview_address(&database, "bc1qbbb", 100, Some("b-label"), None, None);
        overview_address(&database, "bc1qaaa", 100, Some("a-label"), None, None);
        overview_address(&database, "bc1qccc", 300, None, None, None);
        confirmed_tx(&database, "bc1qbbb", "tx-b1", 1_600_000_000);
        confirmed_tx(&database, "bc1qbbb", "tx-b2", 1_700_000_000);
        confirmed_tx(&database, "bc1qccc", "tx-c1", 1_500_000_000);
        let rows = list_overview_rows(&database, &AddressOverviewFilter::default()).unwrap();
        let order: Vec<&str> = rows.iter().map(|row| row.entity.address.as_str()).collect();
        assert_eq!(order, ["bc1qccc", "bc1qbbb", "bc1qaaa"]);
        assert_eq!(rows[0].confirmed_tx_count, 1);
        assert_eq!(rows[0].first_tx_time, Some(1_500_000_000));
        assert_eq!(rows[1].confirmed_tx_count, 2);
        assert_eq!(rows[1].first_tx_time, Some(1_600_000_000));
        assert_eq!(rows[1].last_tx_time, Some(1_700_000_000));
        assert_eq!(rows[2].confirmed_tx_count, 0);
        assert_eq!(rows[2].first_tx_time, None);
        let rows = list_overview_rows(
            &database,
            &AddressOverviewFilter {
                sort: Some((AddressSortColumn::ConfirmedTxCount, SortDirection::Desc)),
                ..AddressOverviewFilter::default()
            },
        )
        .unwrap();
        let order: Vec<&str> = rows.iter().map(|row| row.entity.address.as_str()).collect();
        assert_eq!(order, ["bc1qbbb", "bc1qccc", "bc1qaaa"]);
        let rows = list_overview_rows(
            &database,
            &AddressOverviewFilter {
                sort: Some((AddressSortColumn::Label, SortDirection::Asc)),
                ..AddressOverviewFilter::default()
            },
        )
        .unwrap();
        let order: Vec<&str> = rows.iter().map(|row| row.entity.address.as_str()).collect();
        assert_eq!(order, ["bc1qccc", "bc1qaaa", "bc1qbbb"]);
    }
    #[test]
    fn overview_rows_and_totals_follow_the_scope_filter() {
        let database = Database::open_in_memory().unwrap_or_else(|error| panic!("{error}"));
        overview_address(&database, "bc1qwallet", 100, None, None, Some(1));
        overview_address(&database, "bc1qexchange", 200, None, Some(1), None);
        overview_address(&database, "bc1qplain", 300, None, None, None);
        confirmed_tx(&database, "bc1qwallet", "tx-w1", 1_600_000_000);
        confirmed_tx(&database, "bc1qexchange", "tx-e1", 1_600_000_000);
        let wallets = list_overview_rows(
            &database,
            &AddressOverviewFilter {
                scope: AddressScopeFilter::Wallets,
                ..AddressOverviewFilter::default()
            },
        )
        .unwrap();
        assert_eq!(wallets.len(), 1);
        assert_eq!(wallets[0].entity.address, "bc1qwallet");
        assert_eq!(wallets[0].wallet_name.as_deref(), Some("Ledger"));
        assert_eq!(wallets[0].spendable_balance_sats, 100);
        let exchanges = list_overview_rows(
            &database,
            &AddressOverviewFilter {
                scope: AddressScopeFilter::Exchanges,
                ..AddressOverviewFilter::default()
            },
        )
        .unwrap();
        assert_eq!(exchanges.len(), 1);
        assert_eq!(exchanges[0].entity.address, "bc1qexchange");
        assert_eq!(exchanges[0].exchange_name.as_deref(), Some("Binance"));
        assert_eq!(exchanges[0].spendable_balance_sats, 0);
        assert_eq!(exchanges[0].entity.chain_funded_txo_sum, 200);
        assert_eq!(
            overview_totals(&database, AddressScopeFilter::All).unwrap(),
            (2, 1, 400),
        );
        assert_eq!(
            overview_totals(&database, AddressScopeFilter::Wallets).unwrap(),
            (1, 1, 100),
        );
        assert_eq!(
            overview_totals(&database, AddressScopeFilter::Exchanges).unwrap(),
            (0, 0, 0),
        );
    }
    /// Insert one exchange ledger account assigned to a provider catalog row.
    fn ledger_account(database: &Database, provider_id: i64, name: &str) -> i64 {
        let connection = database.connection().unwrap();
        connection
            .execute(
                "INSERT INTO exchange_accounts (name, provider_id, created_at, last_modified_at)
                 VALUES (?1, ?2, 0, 0)",
                params![name, provider_id],
            )
            .unwrap();
        connection.last_insert_rowid()
    }
    /// Insert one ledger row of `tx_type` into an exchange account.
    fn ledger_tx(database: &Database, account_id: i64, tx_type: &str, fingerprint: &str) {
        ledger_tx_at(database, account_id, tx_type, fingerprint, 1_700_000_000);
    }
    /// Insert one dated ledger row into an exchange account.
    fn ledger_tx_at(
        database: &Database,
        account_id: i64,
        tx_type: &str,
        fingerprint: &str,
        timestamp: i64,
    ) {
        let connection = database
            .connection()
            .unwrap_or_else(|error| panic!("{error}"));
        connection
            .execute(
                "INSERT INTO exchange_transactions (
                    exchange_id, fingerprint, timestamp, tx_type, amount_sats, currency,
                    raw_data, match_state, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, 100, 'BTC', '{}', 'unmatched', 0, 0)",
                params![account_id, fingerprint, timestamp, tx_type],
            )
            .unwrap_or_else(|error| panic!("{error}"));
    }
    #[test]
    fn exchange_scope_counts_ledger_deposits_and_withdrawals() {
        let database = Database::open_in_memory().unwrap_or_else(|error| panic!("{error}"));
        overview_address(&database, "bc1qwallet", 100, None, None, Some(1));
        overview_address(&database, "bc1qexchange", 200, None, Some(1), None);
        confirmed_tx(&database, "bc1qwallet", "tx-w1", 1_600_000_000);
        database
            .connection()
            .unwrap()
            .execute(
                "UPDATE addresses SET exchange_balance_sats = 5000 \
                 WHERE address = 'bc1qexchange'",
                [],
            )
            .unwrap();
        let account = ledger_account(&database, 1, "Binance");
        ledger_tx(&database, account, "deposit", "deposit-1");
        ledger_tx(&database, account, "withdrawal", "withdrawal-1");
        ledger_tx(&database, account, "deposit", "deposit-2");
        for (index, tx_type) in ["buy", "sell", "reward", "unknown"].iter().enumerate() {
            ledger_tx(&database, account, tx_type, &format!("other-{index}"));
        }
        let other = ledger_account(&database, 2, "Revolut");
        ledger_tx(&database, other, "deposit", "revolut-deposit");
        assert_eq!(
            overview_totals(&database, AddressScopeFilter::Exchanges).unwrap(),
            (1, 3, 5_000),
        );
        assert_eq!(
            overview_totals(&database, AddressScopeFilter::All).unwrap(),
            (2, 4, 5_100),
        );
    }
    #[test]
    fn overview_address_count_skips_exchange_addresses_without_a_ledger_balance() {
        let database = Database::open_in_memory().unwrap_or_else(|error| panic!("{error}"));
        overview_address(&database, "bc1qwallet", 100, None, None, Some(1));
        overview_address(&database, "bc1qplain", 300, None, None, None);
        overview_address(&database, "bc1qexchangezero", 200, None, Some(1), None);
        overview_address(&database, "bc1qexchangebalance", 400, None, Some(1), None);
        database
            .connection()
            .unwrap()
            .execute(
                "UPDATE addresses SET exchange_balance_sats = 5000 \
                 WHERE address = 'bc1qexchangebalance'",
                [],
            )
            .unwrap();
        let (count, _, balance) = overview_totals(&database, AddressScopeFilter::All).unwrap();
        assert_eq!(count, 3);
        assert_eq!(balance, 400 + 5_000);
        assert_eq!(
            overview_totals(&database, AddressScopeFilter::Exchanges).unwrap(),
            (1, 0, 5_000),
        );
    }
    #[test]
    fn exchange_scoped_addresses_sort_as_zero_balance() {
        let database = Database::open_in_memory().unwrap_or_else(|error| panic!("{error}"));
        overview_address(&database, "bc1qwallet", 100, None, None, Some(1));
        overview_address(&database, "bc1qexchange", 9_000, None, Some(1), None);
        overview_address(&database, "bc1qplain", 300, None, None, None);
        let rows = list_overview_rows(&database, &AddressOverviewFilter::default()).unwrap();
        let order: Vec<&str> = rows.iter().map(|row| row.entity.address.as_str()).collect();
        assert_eq!(order, ["bc1qplain", "bc1qwallet", "bc1qexchange"]);
        assert_eq!(rows[2].spendable_balance_sats, 0);
        assert_eq!(rows[2].entity.chain_funded_txo_sum, 9_000);
    }
    #[test]
    fn stored_exchange_ledger_balance_is_used_by_overview_sort_and_totals() {
        let database = Database::open_in_memory().unwrap_or_else(|error| panic!("{error}"));
        overview_address(&database, "bc1qwallet", 100, None, None, Some(1));
        overview_address(&database, "bc1qexchange", 9_000, None, Some(1), None);
        database
            .connection()
            .unwrap()
            .execute(
                "UPDATE addresses SET exchange_balance_sats = 5000 WHERE address = 'bc1qexchange'",
                [],
            )
            .unwrap();
        let rows = list_overview_rows(
            &database,
            &AddressOverviewFilter {
                scope: AddressScopeFilter::Exchanges,
                ..AddressOverviewFilter::default()
            },
        )
        .unwrap();
        assert_eq!(rows[0].spendable_balance_sats, 5_000);
        assert_eq!(rows[0].entity.chain_funded_txo_sum, 9_000);
        let (_, _, balance) = overview_totals(&database, AddressScopeFilter::All).unwrap();
        assert_eq!(balance, 5_100);
        let rows = list_overview_rows(&database, &AddressOverviewFilter::default()).unwrap();
        let order: Vec<&str> = rows.iter().map(|row| row.entity.address.as_str()).collect();
        assert_eq!(order, ["bc1qexchange", "bc1qwallet"]);
    }
    #[test]
    fn stats_refresh_does_not_clear_exchange_balance_column() {
        let database = Database::open_in_memory().unwrap();
        overview_address(&database, "bc1qexchange", 100, None, Some(1), None);
        database
            .connection()
            .unwrap()
            .execute(
                "UPDATE addresses SET exchange_balance_sats = 7000 WHERE address = 'bc1qexchange'",
                [],
            )
            .unwrap();
        overview_address(&database, "bc1qexchange", 900, None, Some(1), None);
        let stored = get_address(&database, "bc1qexchange").unwrap().unwrap();
        assert_eq!(stored.chain_funded_txo_sum, 900);
        assert_eq!(
            database
                .connection()
                .unwrap()
                .query_row(
                    "SELECT exchange_balance_sats FROM addresses WHERE address = 'bc1qexchange'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap(),
            7_000,
        );
    }
    #[test]
    fn update_details_rewrites_description_and_owner_and_reports_missing() {
        let database = Database::open_in_memory().unwrap();
        overview_address(&database, "bc1qedit", 100, Some("old"), Some(1), None);
        assert!(update_address_details(&database, "bc1qedit", Some("new"), None, Some(2)).unwrap(),);
        let stored = get_address(&database, "bc1qedit").unwrap().unwrap();
        assert_eq!(stored.description.as_deref(), Some("new"));
        assert_eq!(stored.exchange_id, None);
        assert_eq!(stored.wallet_id, Some(2));
        assert_eq!(stored.chain_funded_txo_sum, 100);
        assert!(update_address_details(&database, "bc1qedit", None, None, None).unwrap(),);
        let stored = get_address(&database, "bc1qedit").unwrap().unwrap();
        assert_eq!(stored.description, None);
        assert_eq!(stored.exchange_id, None);
        assert_eq!(stored.wallet_id, None);
        assert!(!update_address_details(&database, "bc1qmissing", None, None, None).unwrap(),);
    }
    #[test]
    fn updating_to_exchange_purges_full_history_but_keeps_related_history() {
        let database = Database::open_in_memory().unwrap();
        overview_address(&database, "bc1qpromote", 100, Some("cold"), None, Some(2));
        confirmed_tx(&database, "bc1qpromote", "tx-old", 1_600_000_000);
        database
            .connection()
            .unwrap()
            .execute(
                "INSERT INTO transaction_outputs (
                    transaction_id, output_index, scriptpubkey, scriptpubkey_asm,
                    scriptpubkey_type, scriptpubkey_address, value
                 )
                 SELECT id, 0, '0014abcd', 'OP_0 OP_PUSHBYTES_20 abcd',
                        'v0_p2wpkh', 'bc1qpromote', 100
                 FROM transactions WHERE address = 'bc1qpromote'",
                [],
            )
            .unwrap();
        set_tx_index_rate_limited(&database, "bc1qpromote", true).unwrap();
        assert!(
            update_address_details(&database, "bc1qpromote", Some("cold"), Some(1), None).unwrap(),
        );
        let stored = get_address(&database, "bc1qpromote").unwrap().unwrap();
        assert_eq!(stored.exchange_id, Some(1));
        assert_eq!(stored.wallet_id, None);
        assert_eq!(stored.description.as_deref(), Some("cold"));
        assert_eq!(stored.chain_funded_txo_sum, 100);
        assert!(!stored.tx_index_rate_limited);
        assert_eq!(count(&database, "transactions"), 0);
        assert_eq!(count(&database, "transaction_outputs"), 0);
        overview_address(&database, "bc1qkeep", 0, Some("old"), Some(1), None);
        confirmed_tx(&database, "bc1qkeep", "tx-related", 1_600_000_000);
        assert!(update_address_details(&database, "bc1qkeep", Some("new"), Some(1), None).unwrap(),);
        assert_eq!(count(&database, "transactions"), 1);
        overview_address(&database, "bc1qdemote", 0, None, Some(1), None);
        confirmed_tx(&database, "bc1qdemote", "tx-kept", 1_600_000_000);
        assert!(update_address_details(&database, "bc1qdemote", None, None, Some(2)).unwrap(),);
        assert_eq!(count(&database, "transactions"), 2);
    }
    #[test]
    fn exchange_overview_stats_follow_the_provider_ledger() {
        let database = Database::open_in_memory().unwrap();
        overview_address(&database, "bc1qwallet", 100, None, None, Some(1));
        overview_address(&database, "bc1qexchangeanchor", 200, None, Some(1), None);
        overview_address(&database, "bc1qexchangesibling", 0, None, Some(1), None);
        overview_address(&database, "bc1qotherprovider", 300, None, Some(2), None);
        for (address, balance) in [("bc1qexchangeanchor", 200), ("bc1qotherprovider", 300)] {
            database
                .connection()
                .unwrap_or_else(|error| panic!("{error}"))
                .execute(
                    "UPDATE addresses SET exchange_balance_sats = ?2 WHERE address = ?1",
                    params![address, balance],
                )
                .unwrap_or_else(|error| panic!("{error}"));
        }
        confirmed_tx(&database, "bc1qexchangesibling", "tx-e1", 1_600_000_000);
        confirmed_tx(&database, "bc1qexchangesibling", "tx-e2", 1_700_000_000);
        confirmed_tx(&database, "bc1qwallet", "tx-w1", 1_500_000_000);
        let first_account = ledger_account(&database, 1, "Binance 1");
        let second_account = ledger_account(&database, 1, "Binance 2");
        ledger_tx_at(&database, first_account, "deposit", "deposit-1", 1_000);
        ledger_tx_at(
            &database,
            second_account,
            "withdrawal",
            "withdrawal-1",
            2_000,
        );
        ledger_tx_at(&database, first_account, "deposit", "deposit-2", 3_000);
        for (index, tx_type) in ["buy", "sell", "reward", "unknown"].iter().enumerate() {
            ledger_tx_at(
                &database,
                first_account,
                tx_type,
                &format!("other-{index}"),
                9_000 + index as i64,
            );
        }
        let other_account = ledger_account(&database, 2, "Revolut");
        ledger_tx_at(&database, other_account, "deposit", "other-deposit", 4_000);

        let rows = list_overview_rows(&database, &AddressOverviewFilter::default())
            .unwrap_or_else(|error| panic!("{error}"));
        let row = |address: &str| {
            rows.iter()
                .find(|row| row.entity.address == address)
                .unwrap_or_else(|| panic!("missing row {address}"))
        };
        for address in ["bc1qexchangeanchor", "bc1qexchangesibling"] {
            assert_eq!(row(address).confirmed_tx_count, 3);
            assert_eq!(row(address).first_tx_time, Some(1_000));
            assert_eq!(row(address).last_tx_time, Some(3_000));
        }
        assert_eq!(row("bc1qotherprovider").confirmed_tx_count, 1);
        assert_eq!(row("bc1qotherprovider").first_tx_time, Some(4_000));
        assert_eq!(row("bc1qotherprovider").last_tx_time, Some(4_000));
        assert_eq!(row("bc1qwallet").confirmed_tx_count, 1);
        assert_eq!(row("bc1qwallet").first_tx_time, Some(1_500_000_000));
        assert_eq!(row("bc1qwallet").last_tx_time, Some(1_500_000_000));

        let rows = list_overview_rows(
            &database,
            &AddressOverviewFilter {
                sort: Some((AddressSortColumn::ConfirmedTxCount, SortDirection::Desc)),
                ..AddressOverviewFilter::default()
            },
        )
        .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(rows[0].confirmed_tx_count, 3);
        assert_eq!(rows[1].confirmed_tx_count, 3);
        assert_eq!(rows[2].confirmed_tx_count, 1);
        assert_eq!(rows[3].confirmed_tx_count, 1);

        let rows = list_overview_rows(
            &database,
            &AddressOverviewFilter {
                sort: Some((AddressSortColumn::FirstTxTime, SortDirection::Asc)),
                ..AddressOverviewFilter::default()
            },
        )
        .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(rows[0].first_tx_time, Some(1_000));
        assert_eq!(rows[1].first_tx_time, Some(1_000));
        assert_eq!(rows[2].first_tx_time, Some(4_000));

        assert_eq!(
            overview_totals(&database, AddressScopeFilter::All)
                .unwrap_or_else(|error| panic!("{error}")),
            (3, 5, 600),
        );
        assert_eq!(
            overview_totals(&database, AddressScopeFilter::Exchanges)
                .unwrap_or_else(|error| panic!("{error}")),
            (2, 4, 500),
        );
    }
}
