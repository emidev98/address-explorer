//! SQL access to exchange accounts, their ledger transactions, and the
//! aggregate provider balance stored on addresses.
use super::placeholders;
use crate::data::{Database, DatabaseError};
use crate::domain::civil_time;
use crate::domain::exchange::matching::{
    AddressRole, OnChainInput, OnChainOutput, OnChainTransaction,
};
use crate::domain::exchange::{
    ExchangeAccount, ExchangeAccountRow, ExchangeKpiTransaction, ExchangeTransaction,
    ExchangeTxType, MatchState, OnChainLink, OnChainLinkSource,
};
use crate::domain::table::{SortDirection, TablePage};
use rusqlite::{
    params, params_from_iter, Connection, OptionalExtension, ToSql, Transaction,
    TransactionBehavior,
};
use std::collections::{BTreeMap, HashMap, HashSet};
/// Sortable columns of the exchanges list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExchangeAccountSortColumn {
    Name,
    TxCount,
    OnChainOperations,
    FirstTxTime,
    LastTxTime,
    LastModifiedAt,
}
impl ExchangeAccountSortColumn {
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "name" => Some(Self::Name),
            "txs" => Some(Self::TxCount),
            "onchain" | "matched" => Some(Self::OnChainOperations),
            "first_tx" => Some(Self::FirstTxTime),
            "last_tx" => Some(Self::LastTxTime),
            "last_modified" => Some(Self::LastModifiedAt),
            _ => None,
        }
    }
    fn order_expression(self) -> &'static str {
        match self {
            Self::Name => "a.name COLLATE NOCASE",
            Self::TxCount => "tx_count",
            Self::OnChainOperations => "onchain_matched_count",
            Self::FirstTxTime => "first_tx_time",
            Self::LastTxTime => "last_tx_time",
            Self::LastModifiedAt => "a.last_modified_at",
        }
    }
}
/// Sortable columns of one exchange's transaction table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExchangeTransactionSortColumn {
    Timestamp,
    TxType,
    Amount,
    Fee,
    OnChain,
    TxHash,
    Description,
}
impl ExchangeTransactionSortColumn {
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "date" => Some(Self::Timestamp),
            "type" => Some(Self::TxType),
            "amount" => Some(Self::Amount),
            "fee" => Some(Self::Fee),
            "on_chain" => Some(Self::OnChain),
            "tx_hash" => Some(Self::TxHash),
            "description" => Some(Self::Description),
            _ => None,
        }
    }
    fn order_expression(self) -> &'static str {
        match self {
            Self::Timestamp => "timestamp",
            Self::TxType => "tx_type",
            Self::Amount => "amount_sats",
            Self::Fee => "fee",
            Self::OnChain => "COALESCE(on_chain_txid, matched_tx_id)",
            Self::TxHash => "tx_hash",
            Self::Description => "description",
        }
    }
}
/// Paging/sorting of one exchange transaction listing.
#[derive(Debug, Clone, Copy)]
pub struct TransactionPageQuery {
    pub exchange_id: i64,
    pub limit: u32,
    pub offset: u64,
    pub sort: Option<(ExchangeTransactionSortColumn, SortDirection)>,
}
/// One row written by the inspector or the CSV importer.
#[derive(Debug, Clone, PartialEq)]
pub struct ExchangeTransactionWrite {
    pub fingerprint: String,
    pub timestamp: i64,
    pub tx_type: ExchangeTxType,
    pub amount_sats: i64,
    pub currency: String,
    pub fiat_amount: Option<f64>,
    pub fiat_currency: Option<String>,
    /// Satoshis when `fee_currency` is BTC/XBT, the fee currency's units
    /// otherwise. The application normalizes it at the import/save boundary.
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
/// Read one page of exchange accounts that have at least one ledger row.
/// Global KPIs are computed from [`list_kpi_transactions`] by the application
/// service.
pub fn list_accounts(
    database: &Database,
    limit: u32,
    offset: u64,
    sort: Option<(ExchangeAccountSortColumn, SortDirection)>,
) -> Result<TablePage<ExchangeAccountRow>, DatabaseError> {
    let order = match sort {
        Some((ExchangeAccountSortColumn::OnChainOperations, direction)) => {
            format!(
                "onchain_matched_count {} NULLS LAST, onchain_total_count {} NULLS LAST, a.id {}",
                direction.as_sql(),
                direction.as_sql(),
                direction.as_sql(),
            )
        }
        Some((column, direction)) => {
            format!(
                "{} {} NULLS LAST, a.id {}",
                column.order_expression(),
                direction.as_sql(),
                direction.as_sql(),
            )
        }
        None => "tx_count DESC NULLS LAST, a.id DESC".to_string(),
    };
    let sql = format!(
        "SELECT a.id, a.name, a.provider_id, p.name, p.brand_color, a.last_modified_at,
                COUNT(t.id) AS tx_count,
                COALESCE(SUM(CASE WHEN t.tx_type IN ('deposit', 'withdrawal')
                    AND t.match_state <> 'unmatched' THEN 1 ELSE 0 END), 0) AS onchain_matched_count,
                COALESCE(SUM(CASE WHEN t.tx_type IN ('deposit', 'withdrawal')
                    THEN 1 ELSE 0 END), 0) AS onchain_total_count,
                MIN(t.timestamp) AS first_tx_time,
                MAX(t.timestamp) AS last_tx_time
         FROM exchange_accounts a
         LEFT JOIN exchanges_types p ON p.id = a.provider_id
         LEFT JOIN exchange_transactions t ON t.exchange_id = a.id
         GROUP BY a.id
         HAVING COUNT(t.id) > 0
         ORDER BY {order}
         LIMIT ?1 OFFSET ?2",
    );
    let connection = database.connection()?;
    let offset = i64::try_from(offset).unwrap_or(i64::MAX);
    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map(params![limit, offset], |row| {
        Ok(ExchangeAccountRow {
            id: row.get(0)?,
            name: row.get(1)?,
            provider_id: row.get(2)?,
            provider_name: row.get(3)?,
            provider_color: row.get(4)?,
            last_modified_at: row.get(5)?,
            tx_count: row.get(6)?,
            onchain_matched_count: row.get(7)?,
            onchain_total_count: row.get(8)?,
            first_tx_time: row.get(9)?,
            last_tx_time: row.get(10)?,
        })
    })?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row?);
    }
    let total = connection.query_row(
        "SELECT COUNT(*) FROM exchange_accounts a
         WHERE EXISTS (
             SELECT 1 FROM exchange_transactions t WHERE t.exchange_id = a.id
         )",
        [],
        |row| row.get::<_, i64>(0),
    )? as u64;
    Ok(TablePage { items, total })
}
pub fn get_account(database: &Database, id: i64) -> Result<Option<ExchangeAccount>, DatabaseError> {
    let connection = database.connection()?;
    connection
        .query_row(
            "SELECT a.id, a.name, a.provider_id, p.name, a.created_at,
                    a.last_imported_at, a.last_modified_at
             FROM exchange_accounts a
             LEFT JOIN exchanges_types p ON p.id = a.provider_id
             WHERE a.id = ?1",
            [id],
            account_from_row,
        )
        .optional()
        .map_err(Into::into)
}
fn account_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ExchangeAccount> {
    Ok(ExchangeAccount {
        id: row.get(0)?,
        name: row.get(1)?,
        provider_id: row.get(2)?,
        provider_name: row.get(3)?,
        created_at: row.get(4)?,
        last_imported_at: row.get(5)?,
        last_modified_at: row.get(6)?,
    })
}
pub fn create_account(
    database: &Database,
    name: &str,
    provider_id: Option<i64>,
) -> Result<ExchangeAccount, DatabaseError> {
    let now = civil_time::now_epoch_seconds();
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.execute(
        "INSERT INTO exchange_accounts (name, provider_id, created_at, last_modified_at)
         VALUES (?1, ?2, ?3, ?3)",
        params![name, provider_id, now],
    )?;
    let id = transaction.last_insert_rowid();
    if let Some(provider_id) = provider_id {
        refresh_provider_balance_tx(&transaction, provider_id)?;
    }
    transaction.commit()?;
    drop(connection);
    get_account(database, id)?.ok_or_else(|| DatabaseError::new("exchange account was not stored"))
}
pub fn update_account(
    database: &Database,
    id: i64,
    name: &str,
    provider_id: Option<i64>,
) -> Result<ExchangeAccount, DatabaseError> {
    let now = civil_time::now_epoch_seconds();
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let old_provider: Option<i64> = transaction
        .query_row(
            "SELECT provider_id FROM exchange_accounts WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let updated = transaction.execute(
        "UPDATE exchange_accounts SET name = ?2, provider_id = ?3, last_modified_at = ?4
         WHERE id = ?1",
        params![id, name, provider_id, now],
    )?;
    if updated == 0 {
        return Err(DatabaseError::new("exchange account not found"));
    }
    if let Some(old) = old_provider {
        refresh_provider_balance_tx(&transaction, old)?;
    }
    if let Some(new) = provider_id {
        refresh_provider_balance_tx(&transaction, new)?;
    }
    transaction.commit()?;
    drop(connection);
    get_account(database, id)?.ok_or_else(|| DatabaseError::new("exchange account was not stored"))
}
/// Delete several exchange accounts in one transaction.
///
/// Their ledger rows cascade with the accounts. Every affected provider
/// balance is refreshed once after the deletion. Returns the number of
/// deleted account rows.
pub fn delete_accounts(database: &Database, ids: &[i64]) -> Result<usize, DatabaseError> {
    if ids.is_empty() {
        return Ok(0);
    }
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let deleted = delete_accounts_in_transaction(&transaction, ids)?;
    transaction.commit()?;
    Ok(deleted)
}
/// Delete every exchange account that has ledger rows in one transaction.
pub fn delete_listed_accounts(database: &Database) -> Result<usize, DatabaseError> {
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let ids = {
        let mut statement = transaction.prepare(
            "SELECT a.id FROM exchange_accounts a
             WHERE EXISTS (
                 SELECT 1 FROM exchange_transactions t WHERE t.exchange_id = a.id
             )
             ORDER BY a.id",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, i64>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let deleted = if ids.is_empty() {
        0
    } else {
        delete_accounts_in_transaction(&transaction, &ids)?
    };
    transaction.commit()?;
    Ok(deleted)
}
fn delete_accounts_in_transaction(
    transaction: &Transaction<'_>,
    ids: &[i64],
) -> Result<usize, DatabaseError> {
    let placeholders = placeholders(ids.len());
    let provider_ids = {
        let mut statement = transaction.prepare(&format!(
            "SELECT DISTINCT provider_id FROM exchange_accounts
             WHERE id IN ({placeholders}) AND provider_id IS NOT NULL",
        ))?;
        let rows = statement.query_map(params_from_iter(ids.iter()), |row| row.get::<_, i64>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let deleted = transaction.execute(
        &format!("DELETE FROM exchange_accounts WHERE id IN ({placeholders})"),
        params_from_iter(ids.iter()),
    )?;
    for provider_id in provider_ids {
        refresh_provider_balance_tx(transaction, provider_id)?;
    }
    Ok(deleted)
}
/// Ids of every exchange account listed in the table (accounts with ledger rows).
pub fn list_listed_account_ids(database: &Database) -> Result<Vec<i64>, DatabaseError> {
    let connection = database.connection()?;
    let mut statement = connection.prepare(
        "SELECT a.id FROM exchange_accounts a
         WHERE EXISTS (
             SELECT 1 FROM exchange_transactions t WHERE t.exchange_id = a.id
         )
         ORDER BY a.id",
    )?;
    let rows = statement.query_map([], |row| row.get::<_, i64>(0))?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}
/// Refresh the stored ledger balance of one provider.
///
/// The alphabetically first address of the provider receives the aggregate
/// balance of every account linked to it; all other addresses become zero.
/// The real on-chain statistics are never touched.
pub fn refresh_provider_balance(
    connection: &Connection,
    provider_id: i64,
) -> Result<(), DatabaseError> {
    let total: f64 = connection.query_row(
        "SELECT COALESCE(SUM(
             CASE t.tx_type
                 WHEN 'buy' THEN ABS(t.amount_sats)
                 WHEN 'deposit' THEN ABS(t.amount_sats)
                 WHEN 'reward' THEN ABS(t.amount_sats)
                 WHEN 'sell' THEN -ABS(t.amount_sats)
                 WHEN 'withdrawal' THEN -ABS(t.amount_sats)
                 ELSE t.amount_sats
             END
             - CASE WHEN UPPER(TRIM(COALESCE(t.fee_currency, ''))) IN ('BTC', 'XBT')
                    THEN ABS(COALESCE(t.fee, 0)) ELSE 0 END
         ), 0)
         FROM exchange_transactions t
         JOIN exchange_accounts a ON a.id = t.exchange_id
         WHERE a.provider_id = ?1",
        [provider_id],
        |row| row.get(0),
    )?;
    let total = total.round() as i64;
    let anchor: Option<String> = connection.query_row(
        "SELECT MIN(address) FROM addresses WHERE exchange_id = ?1",
        [provider_id],
        |row| row.get(0),
    )?;
    if let Some(anchor) = anchor {
        connection.execute(
            "UPDATE addresses
             SET exchange_balance_sats = CASE WHEN address = ?2 THEN ?3 ELSE 0 END
             WHERE exchange_id = ?1",
            params![provider_id, anchor, total],
        )?;
    }
    Ok(())
}
/// Transaction-scoped wrapper for [`refresh_provider_balance`].
pub fn refresh_provider_balance_tx(
    transaction: &Transaction<'_>,
    provider_id: i64,
) -> Result<(), DatabaseError> {
    refresh_provider_balance(transaction, provider_id)
}
/// Account transactions sorted and paged in the backend.
pub fn list_transactions(
    database: &Database,
    query: &TransactionPageQuery,
) -> Result<TablePage<ExchangeTransaction>, DatabaseError> {
    let (column, direction) = query
        .sort
        .map(|(column, direction)| (column.order_expression(), direction.as_sql()))
        .unwrap_or(("timestamp", "DESC"));
    let sql = format!(
        "SELECT {TRANSACTION_COLUMNS}
         FROM exchange_transactions
         WHERE exchange_id = ?1
         ORDER BY {column} {direction} NULLS LAST, id {direction}
         LIMIT ?2 OFFSET ?3",
    );
    let connection = database.connection()?;
    let offset = i64::try_from(query.offset).unwrap_or(i64::MAX);
    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map(
        params![query.exchange_id, query.limit, offset],
        transaction_from_row,
    )?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row?);
    }
    let total = connection.query_row(
        "SELECT COUNT(*) FROM exchange_transactions WHERE exchange_id = ?1",
        [query.exchange_id],
        |row| row.get::<_, i64>(0),
    )? as u64;
    Ok(TablePage { items, total })
}
/// All transactions of an account, used for fiat KPI conversion.
pub fn list_account_transactions(
    database: &Database,
    exchange_id: i64,
) -> Result<Vec<ExchangeTransaction>, DatabaseError> {
    let connection = database.connection()?;
    let mut statement = connection.prepare(&format!(
        "SELECT {TRANSACTION_COLUMNS} FROM exchange_transactions
         WHERE exchange_id = ?1 ORDER BY timestamp DESC, id DESC",
    ))?;
    let rows = statement.query_map([exchange_id], transaction_from_row)?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row?);
    }
    Ok(items)
}
/// Ledger fields needed to value the exchange KPIs. `exchange_id = None`
/// returns every account for the exchanges list.
pub fn list_kpi_transactions(
    database: &Database,
    exchange_id: Option<i64>,
) -> Result<Vec<ExchangeKpiTransaction>, DatabaseError> {
    let connection = database.connection()?;
    let (sql, params): (&str, Vec<i64>) = match exchange_id {
        Some(id) => (
            "SELECT timestamp, tx_type, amount_sats, fiat_amount, fiat_currency,
                    fee, fee_currency, match_state
             FROM exchange_transactions
             WHERE exchange_id = ?1
             ORDER BY timestamp ASC, id ASC",
            vec![id],
        ),
        None => (
            "SELECT timestamp, tx_type, amount_sats, fiat_amount, fiat_currency,
                    fee, fee_currency, match_state
             FROM exchange_transactions
             ORDER BY timestamp ASC, id ASC",
            Vec::new(),
        ),
    };
    let mut statement = connection.prepare(sql)?;
    let rows = statement.query_map(params_from_iter(params), |row| {
        let tx_type: String = row.get(1)?;
        let match_state: String = row.get(7)?;
        Ok(ExchangeKpiTransaction {
            timestamp: row.get(0)?,
            tx_type: ExchangeTxType::from_str(&tx_type).unwrap_or(ExchangeTxType::Unknown),
            amount_sats: row.get(2)?,
            fiat_amount: row.get(3)?,
            fiat_currency: row.get(4)?,
            fee: row.get(5)?,
            fee_currency: row.get(6)?,
            match_state: MatchState::from_str(&match_state).unwrap_or(MatchState::Unmatched),
            converted_fiat_amount: None,
            converted_fee_amount: None,
        })
    })?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row?);
    }
    Ok(items)
}
pub fn get_transaction(
    database: &Database,
    id: i64,
) -> Result<Option<ExchangeTransaction>, DatabaseError> {
    let connection = database.connection()?;
    connection
        .query_row(
            &format!("SELECT {TRANSACTION_COLUMNS} FROM exchange_transactions WHERE id = ?1",),
            [id],
            transaction_from_row,
        )
        .optional()
        .map_err(Into::into)
}
const TRANSACTION_COLUMNS: &str = "id, exchange_id, fingerprint, timestamp, tx_type,
    amount_sats, currency, fiat_amount, fiat_currency, fee, fee_currency, tx_hash,
    description, raw_data, match_state, matched_tx_id, on_chain_txid,
    on_chain_source, on_chain_linked_at, on_chain_local_addresses,
    is_manually_edited, is_intentional_duplicate";
fn transaction_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ExchangeTransaction> {
    let raw_data: String = row.get(13)?;
    let raw_data = serde_json::from_str(&raw_data).unwrap_or_default();
    let match_state: String = row.get(14)?;
    let match_state = MatchState::from_str(&match_state).unwrap_or(MatchState::Unmatched);
    let tx_type: String = row.get(4)?;
    let tx_type = ExchangeTxType::from_str(&tx_type).unwrap_or(ExchangeTxType::Unknown);
    let on_chain_txid: Option<String> = row.get(16)?;
    let on_chain_source: Option<String> = row.get(17)?;
    let on_chain_linked_at: Option<i64> = row.get(18)?;
    let local_addresses: Option<String> = row.get(19)?;
    let on_chain_link = match (on_chain_txid, on_chain_source, on_chain_linked_at) {
        (Some(txid), Some(source), Some(linked_at)) => Some(OnChainLink {
            txid,
            local_addresses: local_addresses
                .and_then(|value| serde_json::from_str(&value).ok())
                .unwrap_or_default(),
            source: OnChainLinkSource::from_str(&source).unwrap_or(OnChainLinkSource::Manual),
            linked_at,
        }),
        _ => None,
    };
    Ok(ExchangeTransaction {
        id: row.get(0)?,
        exchange_id: row.get(1)?,
        fingerprint: row.get(2)?,
        timestamp: row.get(3)?,
        tx_type,
        amount_sats: row.get(5)?,
        currency: row.get(6)?,
        fiat_amount: row.get(7)?,
        fiat_currency: row.get(8)?,
        converted_fiat_amount: None,
        converted_fiat_currency: None,
        converted_fee_amount: None,
        converted_fee_currency: None,
        fee: row.get(9)?,
        fee_currency: row.get(10)?,
        tx_hash: row.get(11)?,
        description: row.get(12)?,
        raw_data,
        match_state,
        matched_tx_id: row.get(15)?,
        on_chain_link,
        is_manually_edited: row.get::<_, i64>(20)? == 1,
        is_intentional_duplicate: row.get::<_, i64>(21)? == 1,
    })
}
pub fn find_by_fingerprint(
    database: &Database,
    exchange_id: i64,
    fingerprint: &str,
    exclude_id: Option<i64>,
) -> Result<Option<ExchangeTransaction>, DatabaseError> {
    let connection = database.connection()?;
    connection
        .query_row(
            &format!(
                "SELECT {TRANSACTION_COLUMNS} FROM exchange_transactions
                 WHERE exchange_id = ?1 AND fingerprint = ?2
                   AND (?3 IS NULL OR id <> ?3)
                 ORDER BY id LIMIT 1",
            ),
            params![exchange_id, fingerprint, exclude_id],
            transaction_from_row,
        )
        .optional()
        .map_err(Into::into)
}
/// Generate a fingerprint string for a draft. Kept here so every repository
/// write uses the same identity rules as the CSV parser.
pub fn fingerprint_for(
    timestamp: i64,
    amount_sats: i64,
    currency: &str,
    tx_type: ExchangeTxType,
    tx_hash: Option<&str>,
) -> String {
    crate::domain::exchange::csv::build_fingerprint(
        timestamp,
        amount_sats as f64,
        currency,
        tx_type,
        tx_hash,
    )
}
/// Insert or update one manually edited transaction and refresh its provider.
pub fn save_transaction(
    database: &Database,
    exchange_id: i64,
    transaction_id: Option<i64>,
    replace_id: Option<i64>,
    write: &ExchangeTransactionWrite,
) -> Result<ExchangeTransaction, DatabaseError> {
    let now = civil_time::now_epoch_seconds();
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let provider_id: Option<i64> = transaction
        .query_row(
            "SELECT provider_id FROM exchange_accounts WHERE id = ?1",
            [exchange_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    if let Some(replace_id) = replace_id {
        transaction.execute(
            "DELETE FROM exchange_transactions WHERE id = ?1 AND exchange_id = ?2",
            params![replace_id, exchange_id],
        )?;
    }
    let id = if let Some(id) = transaction_id {
        let updated = transaction.execute(
            "UPDATE exchange_transactions SET
                fingerprint = ?3, timestamp = ?4, tx_type = ?5, amount_sats = ?6,
                currency = ?7, fiat_amount = ?8, fiat_currency = ?9, fee = ?10,
                fee_currency = ?11, tx_hash = ?12, description = ?13, raw_data = ?14,
                match_state = ?15, matched_tx_id = ?16, on_chain_txid = ?17,
                on_chain_source = ?18, on_chain_linked_at = ?19,
                on_chain_local_addresses = ?20, is_manually_edited = ?21,
                is_intentional_duplicate = ?22, updated_at = ?23
             WHERE id = ?1 AND exchange_id = ?2",
            params![
                id,
                exchange_id,
                write.fingerprint,
                write.timestamp,
                write.tx_type.as_str(),
                write.amount_sats,
                write.currency,
                write.fiat_amount,
                write.fiat_currency,
                write.fee,
                write.fee_currency,
                write.tx_hash,
                write.description,
                serde_json::to_string(&write.raw_data)?,
                write.match_state.as_str(),
                write.matched_tx_id,
                write.on_chain_link.as_ref().map(|link| link.txid.as_str()),
                write
                    .on_chain_link
                    .as_ref()
                    .map(|link| link.source.as_str()),
                write.on_chain_link.as_ref().map(|link| link.linked_at),
                write
                    .on_chain_link
                    .as_ref()
                    .map(|link| serde_json::to_string(&link.local_addresses))
                    .transpose()?,
                i64::from(write.is_manually_edited),
                i64::from(write.is_intentional_duplicate),
                now,
            ],
        )?;
        if updated == 0 {
            return Err(DatabaseError::new("exchange transaction not found"));
        }
        id
    } else {
        transaction.execute(
            "INSERT INTO exchange_transactions (
                exchange_id, fingerprint, timestamp, tx_type, amount_sats, currency,
                fiat_amount, fiat_currency, fee, fee_currency, tx_hash, description,
                raw_data, match_state, matched_tx_id, on_chain_txid, on_chain_source,
                on_chain_linked_at, on_chain_local_addresses, is_manually_edited,
                is_intentional_duplicate, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?22)",
            params![
                exchange_id,
                write.fingerprint,
                write.timestamp,
                write.tx_type.as_str(),
                write.amount_sats,
                write.currency,
                write.fiat_amount,
                write.fiat_currency,
                write.fee,
                write.fee_currency,
                write.tx_hash,
                write.description,
                serde_json::to_string(&write.raw_data)?,
                write.match_state.as_str(),
                write.matched_tx_id,
                write.on_chain_link.as_ref().map(|link| link.txid.as_str()),
                write
                    .on_chain_link
                    .as_ref()
                    .map(|link| link.source.as_str()),
                write.on_chain_link.as_ref().map(|link| link.linked_at),
                write
                    .on_chain_link
                    .as_ref()
                    .map(|link| serde_json::to_string(&link.local_addresses))
                    .transpose()?,
                i64::from(write.is_manually_edited),
                i64::from(write.is_intentional_duplicate),
                now,
            ],
        )?;
        transaction.last_insert_rowid()
    };
    transaction.execute(
        "UPDATE exchange_accounts SET last_modified_at = ?2 WHERE id = ?1",
        params![exchange_id, now],
    )?;
    if let Some(provider_id) = provider_id {
        refresh_provider_balance_tx(&transaction, provider_id)?;
    }
    transaction.commit()?;
    drop(connection);
    get_transaction(database, id)?
        .ok_or_else(|| DatabaseError::new("exchange transaction was not stored"))
}
/// Delete several ledger transactions of one account in one transaction.
///
/// The account's modification time and the provider balance are refreshed
/// once for the whole batch. Returns the number of deleted rows.
pub fn delete_transactions(
    database: &Database,
    exchange_id: i64,
    ids: &[i64],
) -> Result<usize, DatabaseError> {
    if ids.is_empty() {
        return Ok(0);
    }
    let now = civil_time::now_epoch_seconds();
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let provider_id: Option<i64> = transaction
        .query_row(
            "SELECT provider_id FROM exchange_accounts WHERE id = ?1",
            [exchange_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let id_placeholders = (0..ids.len())
        .map(|index| format!("?{}", index + 2))
        .collect::<Vec<_>>()
        .join(",");
    let mut parameters: Vec<&dyn ToSql> = Vec::with_capacity(ids.len() + 1);
    parameters.push(&exchange_id);
    parameters.extend(ids.iter().map(|id| id as &dyn ToSql));
    let deleted = transaction.execute(
        &format!(
            "DELETE FROM exchange_transactions
             WHERE exchange_id = ?1 AND id IN ({id_placeholders})",
        ),
        parameters.as_slice(),
    )?;
    if deleted > 0 {
        transaction.execute(
            "UPDATE exchange_accounts SET last_modified_at = ?2 WHERE id = ?1",
            params![exchange_id, now],
        )?;
    }
    if let Some(provider_id) = provider_id {
        refresh_provider_balance_tx(&transaction, provider_id)?;
    }
    transaction.commit()?;
    Ok(deleted)
}
/// Delete every ledger transaction of one account in one transaction.
pub fn delete_transactions_for_account(
    database: &Database,
    exchange_id: i64,
) -> Result<usize, DatabaseError> {
    let now = civil_time::now_epoch_seconds();
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let provider_id: Option<i64> = transaction
        .query_row(
            "SELECT provider_id FROM exchange_accounts WHERE id = ?1",
            [exchange_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let deleted = transaction.execute(
        "DELETE FROM exchange_transactions WHERE exchange_id = ?1",
        [exchange_id],
    )?;
    if deleted > 0 {
        transaction.execute(
            "UPDATE exchange_accounts SET last_modified_at = ?2 WHERE id = ?1",
            params![exchange_id, now],
        )?;
    }
    if let Some(provider_id) = provider_id {
        refresh_provider_balance_tx(&transaction, provider_id)?;
    }
    transaction.commit()?;
    Ok(deleted)
}
/// Insert already deduplicated imported rows and refresh the provider.
pub fn insert_imported_transactions(
    database: &Database,
    exchange_id: i64,
    rows: &[ExchangeTransactionWrite],
    last_imported_at: i64,
) -> Result<(), DatabaseError> {
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let provider_id: Option<i64> = transaction
        .query_row(
            "SELECT provider_id FROM exchange_accounts WHERE id = ?1",
            [exchange_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    for write in rows {
        transaction.execute(
            "INSERT INTO exchange_transactions (
                exchange_id, fingerprint, timestamp, tx_type, amount_sats, currency,
                fiat_amount, fiat_currency, fee, fee_currency, tx_hash, description,
                raw_data, match_state, matched_tx_id, on_chain_txid, on_chain_source,
                on_chain_linked_at, on_chain_local_addresses, is_manually_edited,
                is_intentional_duplicate, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?22)",
            params![
                exchange_id,
                write.fingerprint,
                write.timestamp,
                write.tx_type.as_str(),
                write.amount_sats,
                write.currency,
                write.fiat_amount,
                write.fiat_currency,
                write.fee,
                write.fee_currency,
                write.tx_hash,
                write.description,
                serde_json::to_string(&write.raw_data)?,
                write.match_state.as_str(),
                write.matched_tx_id,
                write.on_chain_link.as_ref().map(|link| link.txid.as_str()),
                write
                    .on_chain_link
                    .as_ref()
                    .map(|link| link.source.as_str()),
                write.on_chain_link.as_ref().map(|link| link.linked_at),
                write
                    .on_chain_link
                    .as_ref()
                    .map(|link| serde_json::to_string(&link.local_addresses))
                    .transpose()?,
                i64::from(write.is_manually_edited),
                i64::from(write.is_intentional_duplicate),
                last_imported_at,
            ],
        )?;
    }
    transaction.execute(
        "UPDATE exchange_accounts SET last_imported_at = ?2, last_modified_at = ?2 WHERE id = ?1",
        params![exchange_id, last_imported_at],
    )?;
    if let Some(provider_id) = provider_id {
        refresh_provider_balance_tx(&transaction, provider_id)?;
    }
    transaction.commit()?;
    Ok(())
}
/// Existing fingerprints and on-chain claims of one account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExistingIdentities {
    /// Deterministic duplicate identities of the account's ledger rows.
    pub fingerprints: HashSet<String>,
    /// On-chain txids already linked to any row of the account.
    pub linked_txids: HashSet<String>,
    /// On-chain txids claimed by a row marked as an intentional duplicate.
    /// Those claims are exempt from the one-to-one amount/date rule.
    pub shareable_txids: HashSet<String>,
}
/// Existing fingerprints, linked on-chain txids, and duplicate-shareable
/// txids of one account.
pub fn existing_identities(
    database: &Database,
    exchange_id: i64,
) -> Result<ExistingIdentities, DatabaseError> {
    let connection = database.connection()?;
    let mut statement = connection.prepare(
        "SELECT fingerprint, COALESCE(on_chain_txid, matched_tx_id),
                is_intentional_duplicate
         FROM exchange_transactions WHERE exchange_id = ?1",
    )?;
    let rows = statement.query_map([exchange_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, i64>(2)?,
        ))
    })?;
    let mut fingerprints = HashSet::new();
    let mut linked = HashSet::new();
    let mut shareable = HashSet::new();
    for row in rows {
        let (fingerprint, txid, intentional_duplicate) = row?;
        fingerprints.insert(fingerprint);
        if let Some(txid) = txid {
            if intentional_duplicate == 1 {
                shareable.insert(txid.clone());
            }
            linked.insert(txid);
        }
    }
    Ok(ExistingIdentities {
        fingerprints,
        linked_txids: linked,
        shareable_txids: shareable,
    })
}
/// Largest candidate set loaded for one matching pass.
pub const MATCH_CANDIDATE_CAP: usize = 5_000;
/// Time and provider scope of one candidate load.
#[derive(Debug, Clone, Copy)]
pub struct MatchLoadScope {
    pub provider_id: Option<i64>,
    pub from_time: i64,
    pub to_time: i64,
}
/// Ledger-side context needed to score one row.
#[derive(Debug, Clone, Default)]
pub struct MatchContextRow {
    pub counterparty: Option<String>,
    pub counterparty_seen: u32,
    pub provider_id: Option<i64>,
    pub price_deviation: Option<f64>,
}
fn role_from_str(value: &str) -> AddressRole {
    match value {
        "local_wallet" => AddressRole::LocalWallet,
        "local_exchange" => AddressRole::LocalExchange,
        _ => AddressRole::External,
    }
}
/// Stored addresses of one exchange provider, alphabetically, capped.
pub fn list_provider_addresses(
    database: &Database,
    provider_id: i64,
    limit: usize,
) -> Result<Vec<String>, DatabaseError> {
    let connection = database.connection()?;
    let mut statement = connection.prepare(
        "SELECT address FROM addresses
         WHERE exchange_id = ?1
         ORDER BY address
         LIMIT ?2",
    )?;
    let rows = statement.query_map(params![provider_id, limit as i64], |row| row.get(0))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}
/// Load the ledger row's counterparty, its reuse count, and provider.
pub fn load_match_context(
    database: &Database,
    transaction_id: i64,
) -> Result<MatchContextRow, DatabaseError> {
    let connection = database.connection()?;
    connection
        .query_row(
            "SELECT e.counterparty_address, e.provider_id,
                    COALESCE(c.seen_count, 0), p.price_deviation
             FROM v_exchange_ledger_enriched e
             LEFT JOIN v_exchange_account_counterparties c
               ON c.exchange_id = e.exchange_id
              AND c.counterparty_address = e.counterparty_address
              AND c.tx_type = e.tx_type
             LEFT JOIN v_exchange_ledger_price p
               ON p.transaction_id = e.transaction_id
             WHERE e.transaction_id = ?1",
            [transaction_id],
            |row| {
                Ok(MatchContextRow {
                    counterparty: row.get(0)?,
                    provider_id: row.get(1)?,
                    counterparty_seen: row.get::<_, i64>(2)? as u32,
                    price_deviation: row.get(3)?,
                })
            },
        )
        .optional()
        .map(|row| row.unwrap_or_default())
        .map_err(Into::into)
}
/// How often an account already used a counterparty for one type.
pub fn counterparty_seen(
    database: &Database,
    exchange_id: i64,
    tx_type: ExchangeTxType,
    counterparty: &str,
) -> Result<u32, DatabaseError> {
    let connection = database.connection()?;
    let seen: Option<i64> = connection
        .query_row(
            "SELECT COALESCE(seen_count, 0) FROM v_exchange_account_counterparties
             WHERE exchange_id = ?1 AND tx_type = ?2
               AND counterparty_address = ?3 COLLATE NOCASE",
            params![exchange_id, tx_type.as_str(), counterparty],
            |row| row.get(0),
        )
        .optional()?;
    Ok(seen.unwrap_or(0) as u32)
}
/// Candidate query: rows with movement and provider-related rows first, so a
/// capped load keeps the strongest scope.
const MATCH_CANDIDATE_SQL: &str = r#"
SELECT f.transaction_id, f.txid, f.fee,
       COALESCE(f.block_time, f.relevant_time) AS block_time,
       f.fee_rate_sat_vb, f.relevant_time, f.confirmed,
       f.input_count, f.output_count,
       COALESCE(f.max_equal_outputs, 0) AS max_equal_outputs,
       f.wallet_received_sats, f.wallet_spent_sats,
       f.exchange_received_sats, f.exchange_spent_sats,
       f.external_received_sats, f.external_spent_sats,
       f.change_address_count,
       (EXISTS (
            SELECT 1 FROM v_transaction_input_roles i
             WHERE i.transaction_id = t.id
               AND i.exchange_provider_id = ?4)
        OR EXISTS (
            SELECT 1 FROM v_transaction_output_roles o
             WHERE o.transaction_id = t.id
               AND o.exchange_provider_id = ?4)) AS provider_scope
FROM transactions t
JOIN v_transaction_flow f ON f.transaction_id = t.id
WHERE t.confirmed = 1
  AND t.block_time BETWEEN ?1 AND ?2
  AND (f.wallet_received_sats + f.wallet_spent_sats
       + f.exchange_received_sats + f.exchange_spent_sats
       + f.external_received_sats + f.external_spent_sats) > 0
UNION ALL
SELECT f.transaction_id, f.txid, f.fee,
       COALESCE(f.block_time, f.relevant_time) AS block_time,
       f.fee_rate_sat_vb, f.relevant_time, f.confirmed,
       f.input_count, f.output_count,
       COALESCE(f.max_equal_outputs, 0) AS max_equal_outputs,
       f.wallet_received_sats, f.wallet_spent_sats,
       f.exchange_received_sats, f.exchange_spent_sats,
       f.external_received_sats, f.external_spent_sats,
       f.change_address_count,
       (EXISTS (
            SELECT 1 FROM v_transaction_input_roles i
             WHERE i.transaction_id = t.id
               AND i.exchange_provider_id = ?4)
        OR EXISTS (
            SELECT 1 FROM v_transaction_output_roles o
             WHERE o.transaction_id = t.id
               AND o.exchange_provider_id = ?4)) AS provider_scope
FROM transactions t
JOIN v_transaction_flow f ON f.transaction_id = t.id
WHERE t.confirmed = 0
  AND t.block_time IS NULL
  AND f.relevant_time >= unixepoch('now', '-24 hours')
  AND (f.wallet_received_sats + f.wallet_spent_sats
       + f.exchange_received_sats + f.exchange_spent_sats
       + f.external_received_sats + f.external_spent_sats) > 0
ORDER BY provider_scope DESC, relevant_time DESC, transaction_id ASC
LIMIT ?3
"#;
/// Load candidates through the role and flow views inside one bounded window.
///
/// One txid can be cached under several addresses. The loader keeps the
/// smallest cached id per txid, ordered by provider relevance and then time,
/// so the representative is stable and carries the same child rows.
pub fn load_match_candidates(
    database: &Database,
    scope: &MatchLoadScope,
    cap: usize,
) -> Result<Vec<OnChainTransaction>, DatabaseError> {
    let connection = database.connection()?;
    let mut statement = connection.prepare(MATCH_CANDIDATE_SQL)?;
    let rows = statement.query_map(
        params![
            scope.from_time,
            scope.to_time,
            cap.min(MATCH_CANDIDATE_CAP) as i64,
            scope.provider_id
        ],
        |row| {
            Ok(OnChainTransaction {
                txid: row.get(1)?,
                fee_sats: row.get(2)?,
                block_time: row.get(3)?,
                relevant_time: row.get(5)?,
                confirmed: row.get::<_, i64>(6)? == 1,
                fee_rate_sat_vb: row.get(4)?,
                input_count: row.get::<_, i64>(7)? as usize,
                output_count: row.get::<_, i64>(8)? as usize,
                max_equal_outputs: row.get::<_, i64>(9)? as usize,
                wallet_received_sats: row.get(10)?,
                wallet_spent_sats: row.get(11)?,
                exchange_received_sats: row.get(12)?,
                exchange_spent_sats: row.get(13)?,
                external_received_sats: row.get(14)?,
                external_spent_sats: row.get(15)?,
                change_address_count: row.get::<_, i64>(16)? as usize,
                inputs: Vec::new(),
                outputs: Vec::new(),
                local_addresses: Vec::new(),
                transaction_id: row.get(0)?,
            })
        },
    )?;
    let mut index_by_txid: HashMap<String, usize> = HashMap::new();
    let mut values: Vec<OnChainTransaction> = Vec::new();
    for row in rows {
        let transaction = row?;
        if let Some(&index) = index_by_txid.get(&transaction.txid) {
            if transaction.transaction_id < values[index].transaction_id {
                values[index] = transaction;
            }
        } else {
            index_by_txid.insert(transaction.txid.clone(), values.len());
            values.push(transaction);
        }
    }
    let ids = values
        .iter()
        .map(|value| value.transaction_id)
        .collect::<Vec<_>>();
    let mut index_by_id = HashMap::new();
    for (index, value) in values.iter().enumerate() {
        index_by_id.insert(value.transaction_id, index);
    }
    for chunk in ids.chunks(900) {
        let marks = placeholders(chunk.len());
        let sql = format!(
            "SELECT transaction_id, address, role,
                    exchange_provider_id, value_sats
             FROM v_transaction_input_roles
             WHERE transaction_id IN ({marks})"
        );
        // allow-sql-format: placeholders are generated from the chunk length.
        let mut statement = connection.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(chunk.iter()), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                OnChainInput {
                    value: row.get(4)?,
                    address: row.get(1)?,
                    role: role_from_str(&row.get::<_, String>(2)?),
                    provider_id: row.get(3)?,
                },
            ))
        })?;
        for row in rows {
            let (id, input) = row?;
            if let Some(index) = index_by_id.get(&id) {
                values[*index].inputs.push(input);
            }
        }
        let sql = format!(
            "SELECT transaction_id, address, role,
                    exchange_provider_id, value_sats
             FROM v_transaction_output_roles
             WHERE transaction_id IN ({marks})"
        );
        // allow-sql-format: placeholders are generated from the chunk length.
        let mut statement = connection.prepare(&sql)?;
        let rows = statement.query_map(params_from_iter(chunk.iter()), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                OnChainOutput {
                    value: row.get(4)?,
                    address: row.get(1)?,
                    scriptpubkey_type: String::new(),
                    role: role_from_str(&row.get::<_, String>(2)?),
                    provider_id: row.get(3)?,
                },
            ))
        })?;
        for row in rows {
            let (id, output) = row?;
            if let Some(index) = index_by_id.get(&id) {
                values[*index].outputs.push(output);
            }
        }
    }
    for value in &mut values {
        let mut local = value
            .inputs
            .iter()
            .filter(|input| input.role != AddressRole::External)
            .filter_map(|input| input.address.clone())
            .chain(
                value
                    .outputs
                    .iter()
                    .filter(|output| output.role != AddressRole::External)
                    .filter_map(|output| output.address.clone()),
            )
            .collect::<Vec<_>>();
        local.sort();
        local.dedup();
        value.local_addresses = local;
    }
    Ok(values)
}
/// Load one cached transaction by txid, regardless of its time window.
pub fn load_on_chain_transaction(
    database: &Database,
    txid: &str,
) -> Result<Option<OnChainTransaction>, DatabaseError> {
    let connection = database.connection()?;
    let mut transaction = connection
        .query_row(
            "SELECT transaction_id, txid, fee,
                    COALESCE(block_time, relevant_time) AS block_time,
                    fee_rate_sat_vb, relevant_time, confirmed,
                    input_count, output_count,
                    COALESCE(max_equal_outputs, 0) AS max_equal_outputs,
                    wallet_received_sats, wallet_spent_sats,
                    exchange_received_sats, exchange_spent_sats,
                    external_received_sats, external_spent_sats,
                    change_address_count
             FROM v_transaction_flow
             WHERE txid = ?1 COLLATE NOCASE
             ORDER BY transaction_id ASC
             LIMIT 1",
            [txid],
            |row| {
                Ok(OnChainTransaction {
                    transaction_id: row.get(0)?,
                    txid: row.get(1)?,
                    fee_sats: row.get(2)?,
                    block_time: row.get(3)?,
                    relevant_time: row.get(5)?,
                    confirmed: row.get::<_, i64>(6)? == 1,
                    fee_rate_sat_vb: row.get(4)?,
                    input_count: row.get::<_, i64>(7)? as usize,
                    output_count: row.get::<_, i64>(8)? as usize,
                    max_equal_outputs: row.get::<_, i64>(9)? as usize,
                    wallet_received_sats: row.get(10)?,
                    wallet_spent_sats: row.get(11)?,
                    exchange_received_sats: row.get(12)?,
                    exchange_spent_sats: row.get(13)?,
                    external_received_sats: row.get(14)?,
                    external_spent_sats: row.get(15)?,
                    change_address_count: row.get::<_, i64>(16)? as usize,
                    inputs: Vec::new(),
                    outputs: Vec::new(),
                    local_addresses: Vec::new(),
                })
            },
        )
        .optional()?;
    let Some(mut transaction) = transaction.take() else {
        return Ok(None);
    };
    let mut statement = connection.prepare(
        "SELECT address, role, exchange_provider_id, value_sats
         FROM v_transaction_input_roles WHERE transaction_id = ?1",
    )?;
    let rows = statement.query_map([transaction.transaction_id], |row| {
        Ok(OnChainInput {
            value: row.get(3)?,
            address: row.get(0)?,
            role: role_from_str(&row.get::<_, String>(1)?),
            provider_id: row.get(2)?,
        })
    })?;
    transaction.inputs = rows.collect::<Result<_, _>>()?;
    let mut statement = connection.prepare(
        "SELECT address, role, exchange_provider_id, value_sats
         FROM v_transaction_output_roles WHERE transaction_id = ?1",
    )?;
    let rows = statement.query_map([transaction.transaction_id], |row| {
        Ok(OnChainOutput {
            value: row.get(3)?,
            address: row.get(0)?,
            scriptpubkey_type: String::new(),
            role: role_from_str(&row.get::<_, String>(1)?),
            provider_id: row.get(2)?,
        })
    })?;
    transaction.outputs = rows.collect::<Result<_, _>>()?;
    transaction.local_addresses = transaction
        .inputs
        .iter()
        .filter(|input| input.role != AddressRole::External)
        .filter_map(|input| input.address.clone())
        .chain(
            transaction
                .outputs
                .iter()
                .filter(|output| output.role != AddressRole::External)
                .filter_map(|output| output.address.clone()),
        )
        .collect();
    transaction.local_addresses.sort();
    transaction.local_addresses.dedup();
    Ok(Some(transaction))
}
/// Update only the reconciliation state/link of one ledger row. Ledger
/// amounts are untouched, so the provider balance does not change. A confirmed
/// reuse marks the row as an intentional duplicate; ordinary links and clears
/// preserve the row's existing duplicate flag.
pub fn set_link(
    database: &Database,
    exchange_id: i64,
    id: i64,
    match_state: MatchState,
    matched_tx_id: Option<&str>,
    link: Option<&OnChainLink>,
    mark_shareable: bool,
) -> Result<ExchangeTransaction, DatabaseError> {
    let now = civil_time::now_epoch_seconds();
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let updated = transaction.execute(
        "UPDATE exchange_transactions SET
            match_state = ?3, matched_tx_id = ?4, on_chain_txid = ?5,
            on_chain_source = ?6, on_chain_linked_at = ?7,
            on_chain_local_addresses = ?8, updated_at = ?9,
            is_intentional_duplicate = CASE WHEN ?10 = 1
                THEN 1 ELSE is_intentional_duplicate END
         WHERE id = ?1 AND exchange_id = ?2",
        params![
            id,
            exchange_id,
            match_state.as_str(),
            matched_tx_id,
            link.map(|link| link.txid.as_str()),
            link.map(|link| link.source.as_str()),
            link.map(|link| link.linked_at),
            link.map(|link| serde_json::to_string(&link.local_addresses))
                .transpose()?,
            now,
            i64::from(mark_shareable),
        ],
    )?;
    if updated == 0 {
        return Err(DatabaseError::new("exchange transaction not found"));
    }
    transaction.execute(
        "UPDATE exchange_accounts SET last_modified_at = ?2 WHERE id = ?1",
        params![exchange_id, now],
    )?;
    transaction.commit()?;
    drop(connection);
    get_transaction(database, id)?
        .ok_or_else(|| DatabaseError::new("exchange transaction was not stored"))
}
/// Persist reconciliation results for all rows of one account atomically.
pub fn update_match_states(
    database: &Database,
    exchange_id: i64,
    updates: &[(i64, MatchState, Option<String>, Option<OnChainLink>)],
) -> Result<(), DatabaseError> {
    if updates.is_empty() {
        return Ok(());
    }
    let now = civil_time::now_epoch_seconds();
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let provider_id: Option<i64> = transaction
        .query_row(
            "SELECT provider_id FROM exchange_accounts WHERE id = ?1",
            [exchange_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    for (id, state, matched_txid, link) in updates {
        transaction.execute(
            "UPDATE exchange_transactions SET
                match_state = ?3, matched_tx_id = ?4, on_chain_txid = ?5,
                on_chain_source = ?6, on_chain_linked_at = ?7,
                on_chain_local_addresses = ?8, updated_at = ?9
             WHERE id = ?1 AND exchange_id = ?2",
            params![
                id,
                exchange_id,
                state.as_str(),
                matched_txid,
                link.as_ref().map(|link| link.txid.as_str()),
                link.as_ref().map(|link| link.source.as_str()),
                link.as_ref().map(|link| link.linked_at),
                link.as_ref()
                    .map(|link| serde_json::to_string(&link.local_addresses))
                    .transpose()?,
                now,
            ],
        )?;
    }
    transaction.execute(
        "UPDATE exchange_accounts SET last_modified_at = ?2 WHERE id = ?1",
        params![exchange_id, now],
    )?;
    if let Some(provider_id) = provider_id {
        refresh_provider_balance_tx(&transaction, provider_id)?;
    }
    transaction.commit()?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::repositories::addresses as address_repository;
    use crate::domain::address::StoredAddress;
    use crate::domain::exchange::ExchangeTxType;
    fn address(value: &str, exchange_id: Option<i64>) -> StoredAddress {
        StoredAddress {
            address: value.to_string(),
            exchange_id,
            ..StoredAddress::default()
        }
    }
    fn ledger_write(
        amount_sats: i64,
        tx_type: ExchangeTxType,
        fee: Option<f64>,
    ) -> ExchangeTransactionWrite {
        ExchangeTransactionWrite {
            fingerprint: format!("{amount_sats}-{}-{fee:?}", tx_type.as_str()),
            timestamp: 1_700_000_000,
            tx_type,
            amount_sats,
            currency: "BTC".into(),
            fiat_amount: None,
            fiat_currency: None,
            fee,
            fee_currency: fee.map(|_| "BTC".to_string()),
            tx_hash: None,
            description: None,
            raw_data: BTreeMap::new(),
            match_state: MatchState::Unmatched,
            matched_tx_id: None,
            on_chain_link: None,
            is_manually_edited: false,
            is_intentional_duplicate: false,
        }
    }
    fn stored_balance(database: &Database, address: &str) -> i64 {
        database
            .connection()
            .unwrap()
            .query_row(
                "SELECT exchange_balance_sats FROM addresses WHERE address = ?1",
                [address],
                |row| row.get(0),
            )
            .unwrap()
    }
    #[test]
    fn provider_addresses_are_alphabetical_and_capped() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        for value in ["bc1qc", "bc1qa", "bc1qb"] {
            let stored = address(value, Some(1));
            address_repository::insert_address(&database, &stored).unwrap(); // allow-unwrap: test setup.
        }
        address_repository::insert_address(&database, &address("bc1qd", Some(2))).unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            list_provider_addresses(&database, 1, 2).unwrap(), // allow-unwrap: test setup.
            ["bc1qa".to_string(), "bc1qb".to_string()],
        );
        assert_eq!(
            list_provider_addresses(&database, 1, 10).unwrap(), // allow-unwrap: test setup.
            [
                "bc1qa".to_string(),
                "bc1qb".to_string(),
                "bc1qc".to_string()
            ],
        );
        let none = list_provider_addresses(&database, 3, 10).unwrap(); // allow-unwrap: test setup.
        assert!(none.is_empty());
    }
    #[test]
    fn ledger_balance_uses_type_direction_and_subtracts_btc_fees() {
        let database = Database::open_in_memory().unwrap();
        address_repository::insert_address(&database, &address("bc1qa", Some(1))).unwrap();
        address_repository::insert_address(&database, &address("bc1qz", Some(1))).unwrap();
        let account = create_account(&database, "Binance", Some(1)).unwrap();
        let writes = vec![
            ledger_write(100_000_000, ExchangeTxType::Buy, None),
            ledger_write(-30_000_000, ExchangeTxType::Sell, None),
            ledger_write(-10_000_000, ExchangeTxType::Withdrawal, None),
            ledger_write(20_000_000, ExchangeTxType::Deposit, None),
            ledger_write(5_000_000, ExchangeTxType::Reward, None),
            ledger_write(1_000_000, ExchangeTxType::Buy, Some(25_000.0)),
        ];
        insert_imported_transactions(&database, account.id, &writes, 1_700_000_000).unwrap();
        assert_eq!(stored_balance(&database, "bc1qa"), 85_975_000);
        assert_eq!(stored_balance(&database, "bc1qz"), 0);
    }
    #[test]
    fn multiple_accounts_sum_and_providerless_accounts_are_ignored() {
        let database = Database::open_in_memory().unwrap();
        address_repository::insert_address(&database, &address("bc1qa", Some(1))).unwrap();
        let first = create_account(&database, "Binance", Some(1)).unwrap();
        let second = create_account(&database, "Binance savings", Some(1)).unwrap();
        let ignored = create_account(&database, "Unlinked", None).unwrap();
        insert_imported_transactions(
            &database,
            first.id,
            &[ledger_write(10_000_000, ExchangeTxType::Buy, None)],
            1,
        )
        .unwrap();
        insert_imported_transactions(
            &database,
            second.id,
            &[ledger_write(5_000_000, ExchangeTxType::Deposit, None)],
            1,
        )
        .unwrap();
        insert_imported_transactions(
            &database,
            ignored.id,
            &[ledger_write(99_000_000, ExchangeTxType::Buy, None)],
            1,
        )
        .unwrap();
        assert_eq!(stored_balance(&database, "bc1qa"), 15_000_000);
    }
    #[test]
    fn anchor_moves_with_alphabetical_order_and_deletion() {
        let database = Database::open_in_memory().unwrap();
        address_repository::insert_address(&database, &address("bc1qm", Some(1))).unwrap();
        address_repository::insert_address(&database, &address("bc1qz", Some(1))).unwrap();
        let account = create_account(&database, "Kraken", Some(1)).unwrap();
        insert_imported_transactions(
            &database,
            account.id,
            &[ledger_write(7_000_000, ExchangeTxType::Buy, None)],
            1,
        )
        .unwrap();
        assert_eq!(stored_balance(&database, "bc1qm"), 7_000_000);
        address_repository::insert_address(&database, &address("bc1qa", Some(1))).unwrap();
        assert_eq!(stored_balance(&database, "bc1qa"), 7_000_000);
        assert_eq!(stored_balance(&database, "bc1qm"), 0);
        address_repository::delete_addresses(&database, &["bc1qa".to_string()]).unwrap();
        assert_eq!(stored_balance(&database, "bc1qm"), 7_000_000);
        assert_eq!(stored_balance(&database, "bc1qz"), 0);
    }
    #[test]
    fn stats_refresh_preserves_the_stored_ledger_balance() {
        let database = Database::open_in_memory().unwrap();
        let mut anchor = address("bc1qa", Some(1));
        anchor.chain_funded_txo_sum = 100;
        address_repository::insert_address(&database, &anchor).unwrap();
        let account = create_account(&database, "OKX", Some(1)).unwrap();
        insert_imported_transactions(
            &database,
            account.id,
            &[ledger_write(4_000_000, ExchangeTxType::Deposit, None)],
            1,
        )
        .unwrap();
        assert_eq!(stored_balance(&database, "bc1qa"), 4_000_000);
        let mut refreshed = address("bc1qa", Some(1));
        refreshed.chain_funded_txo_sum = 900;
        address_repository::insert_address(&database, &refreshed).unwrap();
        assert_eq!(stored_balance(&database, "bc1qa"), 4_000_000);
    }
    #[test]
    fn deleting_a_transaction_and_moving_account_provider_refresh_balances() {
        let database = Database::open_in_memory().unwrap();
        address_repository::insert_address(&database, &address("bc1qa", Some(1))).unwrap();
        address_repository::insert_address(&database, &address("bc1qb", Some(2))).unwrap();
        let account = create_account(&database, "Exchange", Some(1)).unwrap();
        let write = ledger_write(3_000_000, ExchangeTxType::Buy, None);
        insert_imported_transactions(&database, account.id, std::slice::from_ref(&write), 1)
            .unwrap();
        assert_eq!(stored_balance(&database, "bc1qa"), 3_000_000);
        update_account(&database, account.id, "Exchange", Some(2)).unwrap();
        assert_eq!(stored_balance(&database, "bc1qa"), 0);
        assert_eq!(stored_balance(&database, "bc1qb"), 3_000_000);
        let transactions = list_account_transactions(&database, account.id).unwrap();
        delete_transactions(&database, account.id, &[transactions[0].id]).unwrap();
        assert_eq!(stored_balance(&database, "bc1qb"), 0);
    }
    #[test]
    fn batch_delete_removes_every_selected_account_and_its_rows() {
        let database = Database::open_in_memory().unwrap();
        let first = create_account(&database, "First", None).unwrap();
        let second = create_account(&database, "Second", None).unwrap();
        let kept = create_account(&database, "Kept", None).unwrap();
        for account in [&first, &second, &kept] {
            insert_imported_transactions(
                &database,
                account.id,
                &[ledger_write(1_000_000, ExchangeTxType::Buy, None)],
                1,
            )
            .unwrap();
        }
        let deleted = delete_accounts(&database, &[first.id, second.id]).unwrap();
        assert_eq!(deleted, 2);
        assert!(get_account(&database, first.id).unwrap().is_none());
        assert!(get_account(&database, second.id).unwrap().is_none());
        assert!(get_account(&database, kept.id).unwrap().is_some());
        assert!(list_account_transactions(&database, first.id)
            .unwrap()
            .is_empty());
    }
    #[test]
    fn batch_delete_removes_only_the_selected_transactions() {
        let database = Database::open_in_memory().unwrap();
        let account = create_account(&database, "Batch", None).unwrap();
        insert_imported_transactions(
            &database,
            account.id,
            &[
                ledger_write(1_000_000, ExchangeTxType::Buy, None),
                ledger_write(2_000_000, ExchangeTxType::Deposit, None),
                ledger_write(3_000_000, ExchangeTxType::Reward, None),
            ],
            1,
        )
        .unwrap();
        let rows = list_account_transactions(&database, account.id).unwrap();
        assert_eq!(rows.len(), 3);
        let deleted =
            delete_transactions(&database, account.id, &[rows[0].id, rows[2].id]).unwrap();
        assert_eq!(deleted, 2);
        let remaining = list_account_transactions(&database, account.id).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, rows[1].id);
    }
    #[test]
    fn account_sort_keys_include_onchain_and_the_legacy_matched_alias() {
        assert_eq!(
            ExchangeAccountSortColumn::from_key("onchain"),
            Some(ExchangeAccountSortColumn::OnChainOperations),
        );
        assert_eq!(
            ExchangeAccountSortColumn::from_key("matched"),
            Some(ExchangeAccountSortColumn::OnChainOperations),
        );
        assert_eq!(ExchangeAccountSortColumn::from_key("unmatched"), None);
    }
    #[test]
    fn account_list_includes_transaction_and_onchain_stats() {
        let database = Database::open_in_memory().unwrap();
        let account = create_account(&database, "Coinbase", Some(1)).unwrap();
        let mut buy = ledger_write(10_000_000, ExchangeTxType::Buy, None);
        buy.match_state = MatchState::HashMatch;
        let mut sell = ledger_write(5_000_000, ExchangeTxType::Sell, None);
        sell.match_state = MatchState::AmountDateMatch;
        let deposit = ledger_write(3_000_000, ExchangeTxType::Deposit, None);
        let mut withdrawal = ledger_write(-2_000_000, ExchangeTxType::Withdrawal, None);
        withdrawal.match_state = MatchState::ManualMatch;
        insert_imported_transactions(&database, account.id, &[buy, sell, deposit, withdrawal], 1)
            .unwrap();
        let page = list_accounts(
            &database,
            25,
            0,
            Some((ExchangeAccountSortColumn::TxCount, SortDirection::Desc)),
        )
        .unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].tx_count, 4);
        assert_eq!(page.items[0].onchain_matched_count, 1);
        assert_eq!(page.items[0].onchain_total_count, 2);
    }
    #[test]
    fn account_list_excludes_accounts_without_ledger_rows() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let empty = create_account(&database, "Empty", None).unwrap(); // allow-unwrap: test setup.
        let first = create_account(&database, "First", None).unwrap(); // allow-unwrap: test setup.
        insert_imported_transactions(
            &database,
            first.id,
            &[ledger_write(1_000_000, ExchangeTxType::Buy, None)],
            1,
        )
        .unwrap(); // allow-unwrap: test setup.
        let second = create_account(&database, "Second", None).unwrap(); // allow-unwrap: test setup.
        insert_imported_transactions(
            &database,
            second.id,
            &[ledger_write(2_000_000, ExchangeTxType::Buy, None)],
            1,
        )
        .unwrap(); // allow-unwrap: test setup.
        let sort = Some((ExchangeAccountSortColumn::TxCount, SortDirection::Desc));
        let page = list_accounts(&database, 1, 0, sort).unwrap(); // allow-unwrap: test setup.
        assert_eq!(page.total, 2);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].name, "Second");
        let next = list_accounts(&database, 1, 1, sort).unwrap(); // allow-unwrap: test setup.
        assert_eq!(next.total, 2);
        assert_eq!(next.items.len(), 1);
        assert_eq!(next.items[0].name, "First");
        assert!(page
            .items
            .iter()
            .chain(&next.items)
            .all(|row| row.id != empty.id));
        let beyond = list_accounts(&database, 1, 2, sort).unwrap(); // allow-unwrap: test setup.
        assert_eq!(beyond.total, 2);
        assert!(beyond.items.is_empty());
    }
    #[test]
    fn kpi_projection_returns_ledger_fields_for_all_or_one_account() {
        let database = Database::open_in_memory().unwrap();
        let first = create_account(&database, "Kraken", Some(1)).unwrap();
        insert_imported_transactions(
            &database,
            first.id,
            &[
                ledger_write(10_000_000, ExchangeTxType::Buy, None),
                ledger_write(5_000_000, ExchangeTxType::Sell, None),
                ledger_write(1_000_000, ExchangeTxType::Reward, None),
                ledger_write(3_000_000, ExchangeTxType::Deposit, None),
                ledger_write(-2_000_000, ExchangeTxType::Withdrawal, None),
            ],
            1,
        )
        .unwrap();
        let second = create_account(&database, "Coinbase", Some(1)).unwrap();
        insert_imported_transactions(
            &database,
            second.id,
            &[ledger_write(7_000_000, ExchangeTxType::Buy, None)],
            1,
        )
        .unwrap();
        let all = list_kpi_transactions(&database, None).unwrap();
        assert_eq!(all.len(), 6);
        assert_eq!(
            all.iter()
                .filter(|row| row.tx_type == ExchangeTxType::Buy)
                .count(),
            2,
        );
        let filtered = list_kpi_transactions(&database, Some(first.id)).unwrap();
        assert_eq!(filtered.len(), 5);
        assert!(filtered.iter().all(|row| row.timestamp > 0));
        assert_eq!(
            filtered.iter().map(|row| row.tx_type).collect::<Vec<_>>(),
            [
                ExchangeTxType::Buy,
                ExchangeTxType::Sell,
                ExchangeTxType::Reward,
                ExchangeTxType::Deposit,
                ExchangeTxType::Withdrawal,
            ],
        );
    }
    #[test]
    fn onchain_operations_sort_uses_matched_then_total_counts() {
        let database = Database::open_in_memory().unwrap();
        let account_a = create_account(&database, "A", Some(1)).unwrap();
        insert_imported_transactions(
            &database,
            account_a.id,
            &[ledger_write(1_000_000, ExchangeTxType::Deposit, None), {
                let mut row = ledger_write(-1_000_000, ExchangeTxType::Withdrawal, None);
                row.match_state = MatchState::HashMatch;
                row
            }],
            1,
        )
        .unwrap();
        let account_b = create_account(&database, "B", Some(1)).unwrap();
        insert_imported_transactions(
            &database,
            account_b.id,
            &[
                {
                    let mut row = ledger_write(2_000_000, ExchangeTxType::Deposit, None);
                    row.match_state = MatchState::HashMatch;
                    row
                },
                {
                    let mut row = ledger_write(-2_000_000, ExchangeTxType::Withdrawal, None);
                    row.match_state = MatchState::HashMatch;
                    row
                },
            ],
            1,
        )
        .unwrap();
        let account_c = create_account(&database, "C", Some(1)).unwrap();
        insert_imported_transactions(
            &database,
            account_c.id,
            &[ledger_write(3_000_000, ExchangeTxType::Buy, None)],
            1,
        )
        .unwrap();
        let page = list_accounts(
            &database,
            25,
            0,
            Some((
                ExchangeAccountSortColumn::OnChainOperations,
                SortDirection::Desc,
            )),
        )
        .unwrap();
        let names: Vec<&str> = page.items.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["B", "A", "C"]);
        assert_eq!(page.items[2].onchain_matched_count, 0);
        assert_eq!(page.items[2].onchain_total_count, 0);
    }
    #[test]
    fn existing_identities_marks_duplicate_claims_as_shareable() {
        let database = Database::open_in_memory().unwrap();
        let account = create_account(&database, "Duplicates", Some(1)).unwrap();
        let link = OnChainLink {
            txid: "duplicate-tx".into(),
            local_addresses: vec!["bc1qduplicate".into()],
            source: OnChainLinkSource::AmountDate,
            linked_at: 1,
        };
        let mut duplicate = ledger_write(1_000, ExchangeTxType::Deposit, None);
        duplicate.on_chain_link = Some(link);
        duplicate.is_intentional_duplicate = true;
        let mut normal = ledger_write(2_000, ExchangeTxType::Deposit, None);
        normal.on_chain_link = Some(OnChainLink {
            txid: "normal-tx".into(),
            local_addresses: Vec::new(),
            source: OnChainLinkSource::Hash,
            linked_at: 1,
        });
        insert_imported_transactions(&database, account.id, &[duplicate, normal], 1).unwrap();
        let identities = existing_identities(&database, account.id).unwrap();
        assert!(identities.linked_txids.contains("duplicate-tx"));
        assert!(identities.shareable_txids.contains("duplicate-tx"));
        assert!(identities.linked_txids.contains("normal-tx"));
        assert!(!identities.shareable_txids.contains("normal-tx"));
    }

    fn chain_address(
        value: &str,
        exchange_id: Option<i64>,
        wallet_id: Option<i64>,
    ) -> StoredAddress {
        StoredAddress {
            address: value.to_string(),
            exchange_id,
            wallet_id,
            ..StoredAddress::default()
        }
    }

    fn insert_chain_transaction(
        database: &Database,
        id: i64,
        address: &str,
        txid: &str,
        fee: i64,
        block_time: i64,
    ) {
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute(
                "INSERT INTO transactions (
                    id, address, txid, version, locktime, size, weight, fee,
                    confirmed, block_height, block_hash, block_time
                 ) VALUES (?1, ?2, ?3, 2, 0, 140, 560, ?4, 1, 1, 'hash', ?5)",
                rusqlite::params![id, address, txid, fee, block_time],
            )
            .unwrap(); // allow-unwrap: test setup.
    }

    #[test]
    fn owner_and_counterparty_views_classify_roles_and_direction() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &chain_address("bc1qwalletrole", None, Some(1)),
        )
        .unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &chain_address("bc1qexchangerole", Some(1), None),
        )
        .unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &chain_address("bc1qexternalrole", None, None),
        )
        .unwrap(); // allow-unwrap: test setup.
        let account = create_account(&database, "Roles", Some(1)).unwrap(); // allow-unwrap: test setup.

        let mut withdrawal = ledger_write(200_000, ExchangeTxType::Withdrawal, None);
        withdrawal.fingerprint = "withdrawal".into();
        withdrawal.raw_data = [
            ("Address".to_string(), "bc1qdestination".to_string()),
            ("Source Address".to_string(), "bc1qexchangerole".to_string()),
            ("Network".to_string(), "Bitcoin".to_string()),
            ("Status".to_string(), "Completed".to_string()),
        ]
        .into_iter()
        .collect();
        let mut deposit = ledger_write(200_000, ExchangeTxType::Deposit, None);
        deposit.fingerprint = "deposit".into();
        deposit.raw_data = [
            ("Address".to_string(), "bc1qdepositaddress".to_string()),
            ("Source Address".to_string(), "bc1qwalletrole".to_string()),
        ]
        .into_iter()
        .collect();
        let mut malformed = ledger_write(300_000, ExchangeTxType::Deposit, None);
        malformed.fingerprint = "malformed".into();
        malformed.raw_data = BTreeMap::new();
        insert_imported_transactions(&database, account.id, &[withdrawal, deposit, malformed], 1)
            .unwrap(); // allow-unwrap: test setup.

        let connection = database.connection().unwrap(); // allow-unwrap: test setup.
        let roles: Vec<(String, String)> = connection
            .prepare(
                "SELECT address, owner_role FROM v_address_owner_role
                 WHERE address IN ('bc1qwalletrole', 'bc1qexchangerole', 'bc1qexternalrole')
                 ORDER BY address",
            )
            .unwrap() // allow-unwrap: test setup.
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap() // allow-unwrap: test setup.
            .collect::<Result<_, _>>()
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            roles,
            [
                ("bc1qexchangerole".to_string(), "local_exchange".to_string()),
                ("bc1qexternalrole".to_string(), "external".to_string()),
                ("bc1qwalletrole".to_string(), "local_wallet".to_string()),
            ]
        );
        let counterparties: Vec<(String, Option<String>)> = connection
            .prepare(
                "SELECT tx_type, counterparty_address FROM v_exchange_ledger_enriched
                 ORDER BY transaction_id",
            )
            .unwrap() // allow-unwrap: test setup.
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap() // allow-unwrap: test setup.
            .collect::<Result<_, _>>()
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            counterparties[0],
            ("withdrawal".into(), Some("bc1qdestination".into()))
        );
        assert_eq!(
            counterparties[1],
            ("deposit".into(), Some("bc1qwalletrole".into()))
        );
    }

    #[test]
    fn flow_view_separates_wallet_exchange_external_and_change() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &chain_address("bc1qwalletflow", None, Some(1)),
        )
        .unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &chain_address("bc1qexchangeflow", Some(1), None),
        )
        .unwrap(); // allow-unwrap: test setup.
        insert_chain_transaction(
            &database,
            1,
            "bc1qexchangeflow",
            "withdrawal-flow",
            140,
            1_700_000_000,
        );
        insert_chain_transaction(
            &database,
            2,
            "bc1qwalletflow",
            "deposit-flow",
            0,
            1_700_000_100,
        );
        let connection = database.connection().unwrap(); // allow-unwrap: test setup.
        connection
            .execute_batch(
                "INSERT INTO transaction_inputs (
                    transaction_id, input_index, prev_txid, prev_vout,
                    prevout_scriptpubkey_address, prevout_value,
                    scriptsig, scriptsig_asm, is_coinbase, sequence
                 ) VALUES
                    (1, 0, 'prev1', 0, 'bc1qexchangeflow', 500000, '', '', 0, 0),
                    (2, 0, 'prev2', 0, 'bc1qwalletflow', 300000, '', '', 0, 0);
                 INSERT INTO transaction_outputs (
                    transaction_id, output_index, scriptpubkey, scriptpubkey_asm,
                    scriptpubkey_type, scriptpubkey_address, value
                 ) VALUES
                    (1, 0, '', '', 'v0_p2wpkh', 'bc1qwalletflow', 200000),
                    (1, 1, '', '', 'v0_p2wpkh', 'bc1qexternalout', 299860),
                    (2, 0, '', '', 'v0_p2wpkh', 'bc1qdepositaddr', 205000),
                    (2, 1, '', '', 'v0_p2wpkh', 'bc1qwalletflow', 95000);",
            )
            .unwrap(); // allow-unwrap: test setup.
        let withdrawal: (i64, i64, i64, i64) = connection
            .query_row(
                "SELECT wallet_received_sats, exchange_spent_sats,
                        external_received_sats, change_address_count
                 FROM v_transaction_flow WHERE transaction_id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(withdrawal, (200000, 500000, 299860, 0));
        let deposit: (i64, i64, i64, i64) = connection
            .query_row(
                "SELECT wallet_spent_sats, external_received_sats,
                        exchange_received_sats, change_address_count
                 FROM v_transaction_flow WHERE transaction_id = 2",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(deposit, (300000, 205000, 0, 1));
    }

    #[test]
    fn price_view_uses_usd_and_cached_rates_but_stays_null_without_data() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let account = create_account(&database, "Prices", Some(1)).unwrap(); // allow-unwrap: test setup.
        let mut usd = ledger_write(299_860, ExchangeTxType::Withdrawal, Some(140.0));
        usd.fingerprint = "usd".into();
        usd.fiat_amount = Some(180.0);
        usd.fiat_currency = Some("USD".into());
        let mut eur = ledger_write(200_000, ExchangeTxType::Deposit, None);
        eur.fingerprint = "eur".into();
        eur.fiat_amount = Some(108.0);
        eur.fiat_currency = Some("EUR".into());
        let mut missing = ledger_write(100_000, ExchangeTxType::Deposit, None);
        missing.fingerprint = "missing".into();
        missing.fiat_amount = Some(60.0);
        missing.fiat_currency = Some("USD".into());
        missing.timestamp = 1;
        insert_imported_transactions(&database, account.id, &[usd, eur, missing], 1).unwrap(); // allow-unwrap: test setup.
        let connection = database.connection().unwrap(); // allow-unwrap: test setup.
        connection
            .execute(
                "INSERT INTO historical_prices (close_time, close, symbol) VALUES (?1, 60000.0, 'USD')",
                [1_699_999_900_i64],
            )
            .unwrap(); // allow-unwrap: test setup.
        connection
            .execute(
                "INSERT INTO fiat_exchange_rates (base, quote, rate_date, rate, fetched_at)
                 VALUES ('EUR', 'USD', '2023-11-14', 1.08, 1)",
                [],
            )
            .unwrap(); // allow-unwrap: test setup.
        let (usd_price, usd_deviation): (Option<f64>, Option<f64>) = connection
            .query_row(
                "SELECT usd_price_at_tx, price_deviation FROM v_exchange_ledger_price
                 WHERE transaction_id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(usd_price, Some(60000.0));
        assert!(usd_deviation.is_some_and(|value| value.abs() < 0.0001));
        let eur_implied: Option<f64> = connection
            .query_row(
                "SELECT implied_usd_price FROM v_exchange_ledger_price WHERE transaction_id = 2",
                [],
                |row| row.get(0),
            )
            .unwrap(); // allow-unwrap: test setup.
        assert!(eur_implied.is_some_and(|value| (value - 58320.0).abs() < 0.001));
        let missing: (Option<f64>, Option<f64>) = connection
            .query_row(
                "SELECT usd_price_at_tx, price_deviation FROM v_exchange_ledger_price
                 WHERE transaction_id = 3",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(missing, (None, None));
    }
    #[test]
    fn match_loader_windows_dedupes_and_maps_roles() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &chain_address("bc1qloaderwallet", None, Some(1)),
        )
        .unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &chain_address("bc1qloaderexchange", Some(1), None),
        )
        .unwrap(); // allow-unwrap: test setup.
        insert_chain_transaction(&database, 1, "bc1qloaderexchange", "duplicate", 250, 1_000);
        insert_chain_transaction(&database, 2, "bc1qloaderwallet", "duplicate", 250, 1_050);
        insert_chain_transaction(&database, 3, "bc1qloaderwallet", "outside", 250, 10_000);
        let connection = database.connection().unwrap(); // allow-unwrap: test setup.
        connection
            .execute_batch(
                "INSERT INTO transaction_inputs (
                    transaction_id, input_index, prev_txid, prev_vout,
                    prevout_scriptpubkey_address, prevout_value,
                    scriptsig, scriptsig_asm, is_coinbase, sequence
                 ) VALUES (1, 0, 'p', 0, 'bc1qloaderexchange', 300000, '', '', 0, 0);
                 INSERT INTO transaction_outputs (
                    transaction_id, output_index, scriptpubkey, scriptpubkey_asm,
                    scriptpubkey_type, scriptpubkey_address, value
                 ) VALUES
                    (1, 0, '', '', 'v0_p2wpkh', 'bc1qloaderwallet', 200000),
                    (2, 0, '', '', 'v0_p2wpkh', 'bc1qloaderwallet', 100000),
                    (3, 0, '', '', 'v0_p2wpkh', 'bc1qloaderwallet', 50000);",
            )
            .unwrap(); // allow-unwrap: test setup.
        drop(connection);
        let loaded = load_match_candidates(
            &database,
            &MatchLoadScope {
                provider_id: Some(1),
                from_time: 900,
                to_time: 1_100,
            },
            10,
        )
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].transaction_id, 1);
        assert_eq!(loaded[0].inputs[0].role, AddressRole::LocalExchange);
        assert_eq!(loaded[0].outputs[0].role, AddressRole::LocalWallet);
        assert_eq!(loaded[0].local_addresses.len(), 2);

        let capped = load_match_candidates(
            &database,
            &MatchLoadScope {
                provider_id: None,
                from_time: 0,
                to_time: 20_000,
            },
            1,
        )
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(capped.len(), 1);
        assert_eq!(capped[0].txid, "outside");
    }
    #[test]
    fn match_loader_keeps_the_smallest_id_for_a_duplicate_txid() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &chain_address("bc1qloaderwallet", None, Some(1)),
        )
        .unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &chain_address("bc1qloaderexchange", Some(1), None),
        )
        .unwrap(); // allow-unwrap: test setup.
        insert_chain_transaction(&database, 1, "bc1qloaderexchange", "duplicate", 250, 1_000);
        insert_chain_transaction(&database, 2, "bc1qloaderwallet", "duplicate", 250, 1_050);
        let connection = database.connection().unwrap(); // allow-unwrap: test setup.
        connection
            .execute_batch(
                "INSERT INTO transaction_outputs (
                    transaction_id, output_index, scriptpubkey, scriptpubkey_asm,
                    scriptpubkey_type, scriptpubkey_address, value
                 ) VALUES
                    (1, 0, '', '', 'v0_p2wpkh', 'bc1qloaderwallet', 50000),
                    (2, 0, '', '', 'v0_p2wpkh', 'bc1qloaderwallet', 50000);",
            )
            .unwrap(); // allow-unwrap: test setup.
        drop(connection);
        let loaded = load_match_candidates(
            &database,
            &MatchLoadScope {
                provider_id: None,
                from_time: 900,
                to_time: 1_100,
            },
            10,
        )
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].transaction_id, 1, "the oldest row wins the txid");
    }
    #[test]
    fn match_loader_prefers_provider_related_rows() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &chain_address("bc1qloaderwallet", None, Some(1)),
        )
        .unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &chain_address("bc1qloaderexchange", Some(1), None),
        )
        .unwrap(); // allow-unwrap: test setup.
        insert_chain_transaction(&database, 1, "bc1qloaderexchange", "provider", 250, 1_000);
        insert_chain_transaction(&database, 2, "bc1qloaderwallet", "other", 250, 2_000);
        let connection = database.connection().unwrap(); // allow-unwrap: test setup.
        connection
            .execute_batch(
                "INSERT INTO transaction_inputs (
                    transaction_id, input_index, prev_txid, prev_vout,
                    prevout_scriptpubkey_address, prevout_value,
                    scriptsig, scriptsig_asm, is_coinbase, sequence
                 ) VALUES (1, 0, 'p', 0, 'bc1qloaderexchange', 300000, '', '', 0, 0);
                 INSERT INTO transaction_outputs (
                    transaction_id, output_index, scriptpubkey, scriptpubkey_asm,
                    scriptpubkey_type, scriptpubkey_address, value
                 ) VALUES
                    (1, 0, '', '', 'v0_p2wpkh', 'bc1qloaderwallet', 200000),
                    (2, 0, '', '', 'v0_p2wpkh', 'bc1qloaderwallet', 100000);",
            )
            .unwrap(); // allow-unwrap: test setup.
        drop(connection);
        let loaded = load_match_candidates(
            &database,
            &MatchLoadScope {
                provider_id: Some(1),
                from_time: 900,
                to_time: 2_100,
            },
            1,
        )
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].txid, "provider");
    }
    #[test]
    fn match_loader_handles_a_pending_row_and_a_null_block_time() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &chain_address("bc1qloaderwallet", None, Some(1)),
        )
        .unwrap(); // allow-unwrap: test setup.
        insert_chain_transaction(&database, 1, "bc1qloaderwallet", "pending", 250, 0);
        let connection = database.connection().unwrap(); // allow-unwrap: test setup.
        connection
            .execute_batch(
                "UPDATE transactions SET confirmed = 0, block_time = NULL,
                    synced_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = 1;
                 INSERT INTO transaction_inputs (
                    transaction_id, input_index, prev_txid, prev_vout,
                    prevout_scriptpubkey_address, prevout_value,
                    scriptsig, scriptsig_asm, is_coinbase, sequence
                 ) VALUES (1, 0, 'p', 0, 'bc1qloaderwallet', 50000, '', '', 0, 0);",
            )
            .unwrap(); // allow-unwrap: test setup.
        drop(connection);
        let loaded = load_match_candidates(
            &database,
            &MatchLoadScope {
                provider_id: None,
                from_time: 900,
                to_time: 20_000,
            },
            10,
        )
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(loaded.len(), 1);
        assert!(!loaded[0].confirmed);
        assert!(loaded[0].block_time > 0, "a pending row uses its sync time");
        assert_eq!(loaded[0].max_equal_outputs, 0);

        let one = load_on_chain_transaction(&database, "pending")
            .unwrap() // allow-unwrap: test setup.
            .unwrap(); // allow-unwrap: test setup.
        assert!(one.block_time > 0);
    }
    #[test]
    fn match_candidate_query_uses_the_block_time_index() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let connection = database.connection().unwrap(); // allow-unwrap: test setup.
        let mut statement = connection
            .prepare(&format!("EXPLAIN QUERY PLAN {MATCH_CANDIDATE_SQL}"))
            .unwrap(); // allow-unwrap: test setup.
        let rows = statement
            .query_map(params![900_i64, 1_100_i64, 5_000_i64, None::<i64>], |row| {
                row.get::<_, String>(3)
            })
            .unwrap(); // allow-unwrap: test setup.
        let plan = rows
            .collect::<Result<Vec<_>, _>>()
            .unwrap() // allow-unwrap: test setup.
            .join("\n");
        assert!(
            plan.contains("idx_transactions_block_time"),
            "candidate query must use the block-time index:\n{plan}"
        );
        assert!(
            !plan.contains("SCAN t"),
            "candidate query must not scan every transaction:\n{plan}"
        );
    }
}
