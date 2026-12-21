//! SQL access to the source rows behind the cost-basis FIFO calculation and
//! the read-time lot computation of the addresses unrealized gain/loss KPI.
#![allow(clippy::should_implement_trait)]
use crate::data::{Database, DatabaseError};
use crate::domain::address::AddressScopeFilter;
use crate::domain::civil_time;
use crate::domain::cost_basis::{fifo_acquire, fifo_dispose, AddressCostBasisQuery, CostBasisLot};
use crate::domain::exchange::{ExchangeTxType, MatchState};
use crate::domain::price::USD_SYMBOL;
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
/// Persistence scope of one cost-basis lot row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostBasisScope {
    Wallet,
    Exchange,
    Withdrawal,
}
#[allow(dead_code)]
impl CostBasisScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wallet => "wallet",
            Self::Exchange => "exchange",
            Self::Withdrawal => "withdrawal",
        }
    }
    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "wallet" => Some(Self::Wallet),
            "exchange" => Some(Self::Exchange),
            "withdrawal" => Some(Self::Withdrawal),
            _ => None,
        }
    }
}
/// Source kind of one cost-basis lot row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostBasisSource {
    Fiat,
    Price,
    Withdrawal,
    Short,
}
#[allow(dead_code)]
impl CostBasisSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fiat => "fiat",
            Self::Price => "price",
            Self::Withdrawal => "withdrawal",
            Self::Short => "short",
        }
    }
    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "fiat" => Some(Self::Fiat),
            "price" => Some(Self::Price),
            "withdrawal" => Some(Self::Withdrawal),
            "short" => Some(Self::Short),
            _ => None,
        }
    }
}
/// One computed cost-basis lot row selected by [`load_lots`].
#[derive(Debug, Clone, PartialEq)]
pub struct CostBasisLotRow {
    pub scope: CostBasisScope,
    pub owner_key: String,
    pub transaction_id: Option<i64>,
    pub output_index: Option<i64>,
    pub source_id: Option<i64>,
    pub sats: i64,
    pub basis_usd: Option<f64>,
    pub source_kind: CostBasisSource,
    pub source_timestamp: i64,
}
/// One stored address balance used as the authority of a cost-basis bucket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerBalance {
    pub address: String,
    pub exchange_id: Option<i64>,
    pub wallet_id: Option<i64>,
    pub balance_sats: i64,
    pub tx_index_rate_limited: bool,
}
/// One unspent confirmed transaction output used to rebuild wallet lots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnspentOutput {
    pub transaction_id: i64,
    pub txid: String,
    pub output_index: i64,
    pub address: String,
    pub sats: i64,
    pub block_time: i64,
}
fn valid_price(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite() && *value > 0.0)
}
fn valid_rate(value: Option<f64>) -> Option<f64> {
    valid_price(value)
}
fn address_scope_fragment(scope: AddressScopeFilter) -> &'static str {
    match scope {
        AddressScopeFilter::All => "1 = 1",
        AddressScopeFilter::Wallets => "a.wallet_id IS NOT NULL",
        AddressScopeFilter::Exchanges => "a.exchange_id IS NOT NULL",
    }
}
fn wallet_address_scope_fragment(scope: AddressScopeFilter) -> &'static str {
    match scope {
        AddressScopeFilter::All => "a.exchange_id IS NULL",
        AddressScopeFilter::Wallets => "a.wallet_id IS NOT NULL",
        AddressScopeFilter::Exchanges => "a.exchange_id IS NOT NULL",
    }
}
#[derive(Debug, Clone)]
struct ComputedLotRow {
    row: CostBasisLotRow,
    seq: i64,
    order: u64,
}
#[derive(Debug, Clone)]
struct WithdrawalLot {
    owner_key: String,
    source_id: i64,
    sats: i64,
    basis_usd: Option<f64>,
    seq: i64,
    order: u64,
}
/// Open lots of the address and provider scopes selected by `query`.
///
/// Withdrawal allocation rows are a private trail and are never returned to
/// the KPI totals. Exchange rows are only loaded for a provider that still
/// has a listed (non-zero) balance anchor. Everything is derived from the
/// ledger and on-chain tables on read; no lot rows are persisted separately.
pub fn load_lots(
    database: &Database,
    query: &AddressCostBasisQuery,
) -> Result<Vec<CostBasisLotRow>, DatabaseError> {
    let connection = database.connection()?;
    let mut computed = compute_lots(&connection, query.scope)?;
    computed.sort_by_key(|item| (item.row.source_timestamp, item.seq, item.order));
    Ok(computed.into_iter().map(|item| item.row).collect())
}
fn compute_lots(
    connection: &Connection,
    scope: AddressScopeFilter,
) -> Result<Vec<ComputedLotRow>, DatabaseError> {
    let mut computed = Vec::new();
    let mut order = 0_u64;
    let listed_providers = if scope == AddressScopeFilter::Wallets {
        BTreeSet::new()
    } else {
        listed_exchange_providers(connection)?
    };
    let mut withdrawals: BTreeMap<String, Vec<WithdrawalLot>> = BTreeMap::new();
    for provider_id in provider_ids(connection)? {
        let ledger_rows = load_provider_ledger_rows(connection, provider_id)?;
        let (exchange_lots, provider_withdrawals) =
            compute_provider_lots(connection, &ledger_rows)?;
        for mut withdrawal in provider_withdrawals {
            withdrawal.order = order;
            order = order.saturating_add(1);
            withdrawals
                .entry(withdrawal.owner_key.clone())
                .or_default()
                .push(withdrawal);
        }
        if scope != AddressScopeFilter::Wallets && listed_providers.contains(&provider_id) {
            for lot in exchange_lots {
                computed.push(ComputedLotRow {
                    row: CostBasisLotRow {
                        scope: CostBasisScope::Exchange,
                        owner_key: provider_id.to_string(),
                        transaction_id: None,
                        output_index: None,
                        source_id: lot.source_id,
                        sats: lot.sats,
                        basis_usd: lot.basis_usd,
                        source_kind: lot.source_kind,
                        source_timestamp: lot.source_timestamp,
                    },
                    seq: 0,
                    order,
                });
                order = order.saturating_add(1);
            }
        }
    }
    for lots in withdrawals.values_mut() {
        lots.sort_by_key(|lot| (lot.seq, lot.order));
    }
    if scope != AddressScopeFilter::Exchanges {
        for address in wallet_owner_addresses(connection, scope)? {
            let rows = compute_wallet_lots(connection, &address, &withdrawals)?;
            for row in rows {
                computed.push(ComputedLotRow { row, seq: 0, order });
                order = order.saturating_add(1);
            }
        }
    }
    Ok(computed)
}
fn listed_exchange_providers(connection: &Connection) -> Result<BTreeSet<i64>, DatabaseError> {
    let mut statement = connection.prepare(
        "SELECT DISTINCT exchange_id FROM addresses
         WHERE exchange_id IS NOT NULL AND exchange_balance_sats <> 0",
    )?;
    let rows = statement.query_map([], |row| row.get::<_, i64>(0))?;
    let mut providers = BTreeSet::new();
    for row in rows {
        providers.insert(row?);
    }
    Ok(providers)
}
fn provider_ids(connection: &Connection) -> Result<Vec<i64>, DatabaseError> {
    let mut statement = connection.prepare(
        "SELECT DISTINCT provider_id FROM exchange_accounts
         WHERE provider_id IS NOT NULL
         ORDER BY provider_id",
    )?;
    let rows = statement.query_map([], |row| row.get::<_, i64>(0))?;
    let mut values = Vec::new();
    for row in rows {
        values.push(row?);
    }
    Ok(values)
}
fn wallet_owner_addresses(
    connection: &Connection,
    scope: AddressScopeFilter,
) -> Result<Vec<String>, DatabaseError> {
    let sql = match scope {
        AddressScopeFilter::All => {
            "SELECT address FROM addresses WHERE exchange_id IS NULL ORDER BY address"
        }
        AddressScopeFilter::Wallets => {
            "SELECT address FROM addresses WHERE wallet_id IS NOT NULL ORDER BY address"
        }
        AddressScopeFilter::Exchanges => return Ok(Vec::new()),
    };
    let mut statement = connection.prepare(sql)?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
    let mut values = Vec::new();
    for row in rows {
        values.push(row?);
    }
    Ok(values)
}
/// Stored addresses and their authority balances for one scope. Exchange
/// addresses carry the provider balance anchor column (non-anchor rows are
/// zero); wallet and unassigned rows carry the chain balance expression.
pub fn load_balances(
    database: &Database,
    scope: AddressScopeFilter,
) -> Result<Vec<OwnerBalance>, DatabaseError> {
    let where_scope = address_scope_fragment(scope);
    let sql = format!(
        "SELECT a.address, a.exchange_id, a.wallet_id,
                CASE WHEN a.exchange_id IS NOT NULL THEN a.exchange_balance_sats
                     ELSE a.chain_funded_txo_sum - a.chain_spent_txo_sum END AS balance_sats,
                a.tx_index_rate_limited
         FROM addresses a
         WHERE {where_scope}
         ORDER BY a.address"
    );
    let connection = database.connection()?;
    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map([], |row| {
        Ok(OwnerBalance {
            address: row.get(0)?,
            exchange_id: row.get(1)?,
            wallet_id: row.get(2)?,
            balance_sats: row.get(3)?,
            tx_index_rate_limited: row.get::<_, i64>(4)? != 0,
        })
    })?;
    let mut values = Vec::new();
    for value in rows {
        values.push(value.map_err(|error| DatabaseError::new(error.to_string()))?);
    }
    Ok(values)
}
/// Number of linked withdrawals in the selected scope that use an
/// approximate amount/date match.
pub fn count_approximate_links(
    database: &Database,
    scope: AddressScopeFilter,
) -> Result<i64, DatabaseError> {
    if matches!(scope, AddressScopeFilter::Wallets) {
        return Ok(0);
    }
    let connection = database.connection()?;
    connection
        .query_row(
            "SELECT COUNT(*) FROM exchange_transactions t
             JOIN exchange_accounts acc ON acc.id = t.exchange_id
             WHERE t.tx_type = 'withdrawal'
               AND t.match_state = 'amount_date_match'
               AND acc.provider_id IN (
                   SELECT a.exchange_id FROM addresses a
                   WHERE a.exchange_id IS NOT NULL AND a.exchange_balance_sats <> 0
               )",
            [],
            |row| row.get(0),
        )
        .map_err(Into::into)
}
fn latest_usd_price(connection: &Connection, timestamp: i64) -> Result<Option<f64>, DatabaseError> {
    let close: Option<f64> = connection
        .query_row(
            "SELECT close FROM historical_prices
             WHERE symbol = ?1 AND close_time <= ?2
             ORDER BY close_time DESC LIMIT 1",
            params![USD_SYMBOL, timestamp],
            |row| row.get(0),
        )
        .optional()?;
    Ok(valid_price(close))
}
fn latest_fiat_rate(
    connection: &Connection,
    base: &str,
    quote: &str,
    date: &str,
) -> Result<Option<f64>, DatabaseError> {
    let base = base.trim().to_ascii_uppercase();
    if base.is_empty() {
        return Ok(None);
    }
    if base == quote {
        return Ok(Some(1.0));
    }
    let rate: Option<f64> = connection
        .query_row(
            "SELECT rate FROM fiat_exchange_rates
             WHERE base = ?1 AND quote = ?2 AND rate_date <= ?3
             ORDER BY rate_date DESC LIMIT 1",
            params![base, quote, date],
            |row| row.get(0),
        )
        .optional()?;
    Ok(valid_rate(rate))
}
/// Query confirmed unspent outputs in the selected address scope, optionally
/// narrowed to one address.
fn query_unspent_outputs(
    connection: &Connection,
    scope: AddressScopeFilter,
    address: Option<&str>,
) -> Result<Vec<UnspentOutput>, DatabaseError> {
    let scope_fragment = wallet_address_scope_fragment(scope);
    let address_filter = if address.is_some() {
        "AND o.scriptpubkey_address = ?1"
    } else {
        ""
    };
    let sql = format!(
        "SELECT transaction_id, txid, output_index, address, sats, block_time FROM (
             SELECT MIN(t.id) AS transaction_id,
                    t.txid AS txid,
                    o.output_index AS output_index,
                    o.scriptpubkey_address AS address,
                    o.value AS sats,
                    t.block_time AS block_time
             FROM transaction_outputs o
             JOIN transactions t ON t.id = o.transaction_id
             JOIN addresses a ON a.address = o.scriptpubkey_address
             WHERE t.confirmed = 1
               AND t.block_time IS NOT NULL
               AND o.scriptpubkey_type <> 'op_return'
               AND o.value > 0
               AND o.scriptpubkey_address IS NOT NULL
               AND ({scope_fragment})
               {address_filter}
               AND NOT EXISTS (
                   SELECT 1 FROM transaction_inputs i
                   WHERE i.prev_txid = t.txid AND i.prev_vout = o.output_index
               )
             GROUP BY t.txid, o.output_index
         )
         ORDER BY block_time, txid, output_index"
    );
    let mut statement = connection.prepare(&sql)?;
    let mut values = Vec::new();
    if let Some(address) = address {
        let rows = statement.query_map([address], unspent_from_row)?;
        for value in rows {
            values.push(value.map_err(|error| DatabaseError::new(error.to_string()))?);
        }
    } else {
        let rows = statement.query_map([], unspent_from_row)?;
        for value in rows {
            values.push(value.map_err(|error| DatabaseError::new(error.to_string()))?);
        }
    }
    Ok(values)
}
fn unspent_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<UnspentOutput> {
    Ok(UnspentOutput {
        transaction_id: row.get(0)?,
        txid: row.get(1)?,
        output_index: row.get(2)?,
        address: row.get(3)?,
        sats: row.get(4)?,
        block_time: row.get(5)?,
    })
}
/// Confirmed unspent outputs of the selected address scope, ordered by block
/// time, txid, and output index.
#[allow(dead_code)] // Kept as the repository read contract; tests call it directly.
pub fn unspent_outputs_tx(
    tx: &Transaction<'_>,
    scope: AddressScopeFilter,
) -> Result<Vec<UnspentOutput>, DatabaseError> {
    query_unspent_outputs(tx, scope, None)
}
#[derive(Debug, Clone)]
struct OpenLot {
    sats: i64,
    basis_usd: Option<f64>,
    source_kind: CostBasisSource,
    source_id: Option<i64>,
    source_timestamp: i64,
}
#[derive(Debug, Clone)]
struct ProviderLedgerRow {
    id: i64,
    timestamp: i64,
    tx_type: ExchangeTxType,
    amount_sats: i64,
    fiat_amount: Option<f64>,
    fiat_currency: Option<String>,
    fee: Option<f64>,
    fee_currency: Option<String>,
    match_state: MatchState,
    on_chain_txid: Option<String>,
}
fn load_provider_ledger_rows(
    connection: &Connection,
    provider_id: i64,
) -> Result<Vec<ProviderLedgerRow>, DatabaseError> {
    let mut statement = connection.prepare(
        "SELECT t.id, t.timestamp, t.tx_type, t.amount_sats, t.fiat_amount,
                t.fiat_currency, t.fee, t.fee_currency, t.match_state, t.on_chain_txid
         FROM exchange_transactions t
         JOIN exchange_accounts a ON a.id = t.exchange_id
         WHERE a.provider_id = ?1
         ORDER BY t.timestamp, t.id",
    )?;
    let rows = statement.query_map([provider_id], |row| {
        Ok(ProviderLedgerRow {
            id: row.get(0)?,
            timestamp: row.get(1)?,
            tx_type: ExchangeTxType::from_str(&row.get::<_, String>(2)?)
                .unwrap_or(ExchangeTxType::Unknown),
            amount_sats: row.get(3)?,
            fiat_amount: row.get(4)?,
            fiat_currency: row.get(5)?,
            fee: row.get(6)?,
            fee_currency: row.get(7)?,
            match_state: MatchState::from_str(&row.get::<_, String>(8)?)
                .unwrap_or(MatchState::Unmatched),
            on_chain_txid: row.get(9)?,
        })
    })?;
    let mut values = Vec::new();
    for row in rows {
        values.push(row?);
    }
    Ok(values)
}
fn apply_acquisition(
    queue: &mut VecDeque<CostBasisLot>,
    meta: &mut VecDeque<OpenLot>,
    sats: i64,
    basis_usd: Option<f64>,
    source_kind: CostBasisSource,
    source_id: Option<i64>,
    source_timestamp: i64,
) {
    let sats = sats.max(0);
    if sats == 0 {
        return;
    }
    let short_total: i64 = queue
        .iter()
        .filter(|lot| lot.sats < 0)
        .map(|lot| lot.sats.saturating_abs())
        .sum();
    let covered = sats.min(short_total);
    let added = sats - covered;
    fifo_acquire(queue, sats, basis_usd);
    let mut cover_left = covered;
    while cover_left > 0 {
        let covers_short = meta.front().is_some_and(|lot| lot.sats < 0);
        if !covers_short {
            break;
        }
        let Some(front) = meta.front_mut() else {
            break;
        };
        let take = cover_left.min(front.sats.saturating_abs());
        front.sats += take;
        cover_left -= take;
        if front.sats == 0 {
            meta.pop_front();
        }
    }
    if added > 0 {
        meta.push_back(OpenLot {
            sats: added,
            basis_usd,
            source_kind,
            source_id,
            source_timestamp,
        });
    }
}
#[allow(clippy::too_many_arguments)]
fn apply_disposal(
    queue: &mut VecDeque<CostBasisLot>,
    meta: &mut VecDeque<OpenLot>,
    sats: i64,
    disposal_basis: Option<f64>,
    source_id: i64,
    source_timestamp: i64,
) -> Vec<CostBasisLot> {
    let sats = sats.max(0);
    if sats == 0 {
        return Vec::new();
    }
    let consumed = fifo_dispose(queue, sats, disposal_basis);
    let consumed_sats: i64 = consumed.iter().map(|lot| lot.sats).sum();
    let mut to_remove = consumed_sats;
    while to_remove > 0 {
        let has_inventory = meta.front().is_some_and(|lot| lot.sats > 0);
        if !has_inventory {
            break;
        }
        let Some(front) = meta.front_mut() else {
            break;
        };
        let take = to_remove.min(front.sats);
        front.sats -= take;
        to_remove -= take;
        if front.sats == 0 {
            meta.pop_front();
        }
    }
    let remainder = sats.saturating_sub(consumed_sats);
    if remainder > 0 {
        meta.push_back(OpenLot {
            sats: -remainder,
            basis_usd: disposal_basis,
            source_kind: CostBasisSource::Short,
            source_id: Some(source_id),
            source_timestamp,
        });
    }
    consumed
}
fn provider_acquisition_basis(
    connection: &Connection,
    row: &ProviderLedgerRow,
    sats: i64,
) -> Result<(Option<f64>, CostBasisSource), DatabaseError> {
    if sats <= 0 {
        return Ok((None, CostBasisSource::Price));
    }
    let date = civil_time::format_date(row.timestamp);
    let fiat_currency = row
        .fiat_currency
        .as_deref()
        .map(|currency| currency.trim().to_ascii_uppercase())
        .filter(|currency| !currency.is_empty());
    if let (Some(fiat_amount), Some(fiat_currency)) = (row.fiat_amount, fiat_currency) {
        if fiat_amount.is_finite() {
            if let Some(amount_rate) =
                latest_fiat_rate(connection, &fiat_currency, USD_SYMBOL, &date)?
            {
                let mut consideration = fiat_amount.abs() * amount_rate;
                let mut fee_usable = true;
                if let (Some(fee), Some(fee_currency)) = (
                    row.fee,
                    row.fee_currency
                        .as_deref()
                        .map(|currency| currency.trim().to_ascii_uppercase())
                        .filter(|currency| !currency.is_empty()),
                ) {
                    if fee.is_finite()
                        && fee.abs() > 0.0
                        && !matches!(fee_currency.as_str(), "BTC" | "XBT")
                    {
                        if let Some(fee_rate) =
                            latest_fiat_rate(connection, &fee_currency, USD_SYMBOL, &date)?
                        {
                            consideration += fee.abs() * fee_rate;
                        } else {
                            fee_usable = false;
                        }
                    }
                }
                if fee_usable {
                    let unit = consideration * 100_000_000.0 / sats as f64;
                    if let Some(unit) = valid_price(Some(unit)) {
                        return Ok((Some(unit), CostBasisSource::Fiat));
                    }
                }
            }
        }
    }
    Ok((
        latest_usd_price(connection, row.timestamp)?,
        CostBasisSource::Price,
    ))
}
fn is_bitcoin_fee_currency(value: &str) -> bool {
    matches!(value.trim().to_ascii_uppercase().as_str(), "BTC" | "XBT")
}
fn compute_provider_lots(
    connection: &Connection,
    ledger_rows: &[ProviderLedgerRow],
) -> Result<(Vec<OpenLot>, Vec<WithdrawalLot>), DatabaseError> {
    let mut queue: VecDeque<CostBasisLot> = VecDeque::new();
    let mut meta: VecDeque<OpenLot> = VecDeque::new();
    let mut withdrawal_seq: BTreeMap<String, i64> = BTreeMap::new();
    let mut withdrawals = Vec::new();
    for row in ledger_rows {
        let abs_amount = row.amount_sats.saturating_abs();
        match row.tx_type {
            ExchangeTxType::Buy | ExchangeTxType::Reward | ExchangeTxType::Deposit => {
                if abs_amount > 0 {
                    let (basis_usd, source_kind) =
                        provider_acquisition_basis(connection, row, abs_amount)?;
                    let source_id = match source_kind {
                        CostBasisSource::Fiat => Some(row.id),
                        _ => None,
                    };
                    apply_acquisition(
                        &mut queue,
                        &mut meta,
                        abs_amount,
                        basis_usd,
                        source_kind,
                        source_id,
                        row.timestamp,
                    );
                }
            }
            ExchangeTxType::Sell | ExchangeTxType::Withdrawal => {
                if abs_amount > 0 {
                    let disposal_basis = latest_usd_price(connection, row.timestamp)?;
                    let consumed = apply_disposal(
                        &mut queue,
                        &mut meta,
                        abs_amount,
                        disposal_basis,
                        row.id,
                        row.timestamp,
                    );
                    if row.tx_type == ExchangeTxType::Withdrawal
                        && row.match_state != MatchState::Unmatched
                    {
                        if let Some(destination) = row
                            .on_chain_txid
                            .as_deref()
                            .map(str::trim)
                            .filter(|value| !value.is_empty())
                        {
                            let mut seq = *withdrawal_seq.get(destination).unwrap_or(&0);
                            for slice in consumed.iter().filter(|slice| slice.sats > 0) {
                                withdrawals.push(WithdrawalLot {
                                    owner_key: destination.to_string(),
                                    source_id: row.id,
                                    sats: slice.sats,
                                    basis_usd: slice.basis,
                                    seq,
                                    order: 0,
                                });
                                seq += 1;
                            }
                            withdrawal_seq.insert(destination.to_string(), seq);
                        }
                    }
                }
            }
            ExchangeTxType::Unknown => {
                if row.amount_sats > 0 {
                    let sats = row.amount_sats;
                    let (basis_usd, source_kind) =
                        provider_acquisition_basis(connection, row, sats)?;
                    let source_id = match source_kind {
                        CostBasisSource::Fiat => Some(row.id),
                        _ => None,
                    };
                    apply_acquisition(
                        &mut queue,
                        &mut meta,
                        sats,
                        basis_usd,
                        source_kind,
                        source_id,
                        row.timestamp,
                    );
                } else if row.amount_sats < 0 {
                    let disposal_basis = latest_usd_price(connection, row.timestamp)?;
                    apply_disposal(
                        &mut queue,
                        &mut meta,
                        abs_amount,
                        disposal_basis,
                        row.id,
                        row.timestamp,
                    );
                }
            }
        }
        if let (Some(fee), Some(fee_currency)) = (row.fee, row.fee_currency.as_deref()) {
            if fee.is_finite() && fee > 0.0 && is_bitcoin_fee_currency(fee_currency) {
                let fee_sats = fee.round() as i64;
                if fee_sats > 0 {
                    let disposal_basis = latest_usd_price(connection, row.timestamp)?;
                    apply_disposal(
                        &mut queue,
                        &mut meta,
                        fee_sats,
                        disposal_basis,
                        row.id,
                        row.timestamp,
                    );
                }
            }
        }
    }
    let exchange_lots = meta.into_iter().filter(|lot| lot.sats != 0).collect();
    Ok((exchange_lots, withdrawals))
}
fn compute_wallet_lots(
    connection: &Connection,
    address: &str,
    withdrawals: &BTreeMap<String, Vec<WithdrawalLot>>,
) -> Result<Vec<CostBasisLotRow>, DatabaseError> {
    let unspent = query_unspent_outputs(connection, AddressScopeFilter::All, Some(address))?;
    if unspent.is_empty() {
        return Ok(Vec::new());
    }
    let mut targets: BTreeMap<String, BTreeMap<i64, &UnspentOutput>> = BTreeMap::new();
    for output in &unspent {
        targets
            .entry(output.txid.clone())
            .or_default()
            .insert(output.output_index, output);
    }
    let mut rows = Vec::new();
    for (txid, target_outputs) in targets {
        let mut slices: Vec<(i64, Option<f64>, i64)> = withdrawals
            .get(&txid)
            .map(|lots| {
                lots.iter()
                    .filter(|lot| lot.sats > 0)
                    .map(|lot| (lot.sats, lot.basis_usd, lot.source_id))
                    .collect()
            })
            .unwrap_or_default();
        let outputs = {
            let mut statement = connection.prepare(
                "SELECT o.output_index, o.scriptpubkey_address, o.value,
                        o.scriptpubkey_type, t.block_time
                 FROM transaction_outputs o
                 JOIN transactions t ON t.id = o.transaction_id
                 WHERE t.txid = ?1
                   AND t.id = (SELECT MIN(id) FROM transactions WHERE txid = ?1)
                 ORDER BY o.output_index",
            )?;
            let rows = statement.query_map([&txid], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                ))
            })?;
            let mut values = Vec::new();
            for row in rows {
                values.push(row?);
            }
            values
        };
        for (output_index, _output_address, value, output_type, block_time) in outputs {
            if output_type == "op_return" || value <= 0 {
                continue;
            }
            let Some(block_time) = block_time else {
                continue;
            };
            let mut output_remaining = value;
            let mut assigned: Vec<(i64, Option<f64>, i64)> = Vec::new();
            for slice in slices.iter_mut() {
                if output_remaining <= 0 {
                    break;
                }
                if slice.0 <= 0 {
                    continue;
                }
                let take = output_remaining.min(slice.0);
                assigned.push((take, slice.1, slice.2));
                slice.0 -= take;
                output_remaining -= take;
            }
            let Some(target) = target_outputs.get(&output_index) else {
                continue;
            };
            for (take, basis_usd, source_id) in assigned {
                rows.push(CostBasisLotRow {
                    scope: CostBasisScope::Wallet,
                    owner_key: address.to_string(),
                    transaction_id: Some(target.transaction_id),
                    output_index: Some(output_index),
                    source_id: Some(source_id),
                    sats: take,
                    basis_usd,
                    source_kind: CostBasisSource::Withdrawal,
                    source_timestamp: block_time,
                });
            }
            if output_remaining > 0 {
                let basis_usd = latest_usd_price(connection, block_time)?;
                rows.push(CostBasisLotRow {
                    scope: CostBasisScope::Wallet,
                    owner_key: address.to_string(),
                    transaction_id: Some(target.transaction_id),
                    output_index: Some(output_index),
                    source_id: None,
                    sats: output_remaining,
                    basis_usd,
                    source_kind: CostBasisSource::Price,
                    source_timestamp: block_time,
                });
            }
        }
    }
    Ok(rows)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::repositories::addresses as address_repository;
    use crate::data::repositories::exchanges as exchange_repository;
    use crate::data::repositories::fiat_rates as rate_repository;
    use crate::data::repositories::prices as price_repository;
    use crate::data::repositories::transactions as transaction_repository;
    use crate::domain::address::StoredAddress;
    use crate::domain::exchange::{OnChainLink, OnChainLinkSource};
    use crate::domain::price::Price;
    use crate::domain::transaction::{TransactionOutput, TransactionRecord, TransactionStatus};
    use std::collections::BTreeMap;
    const ADDRESS: &str = "bc1qcostbasis";
    fn database_with_address(address: &str) -> Database {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: address.to_string(),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        database
    }
    fn count(database: &Database, sql: &str) -> i64 {
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .query_row(sql, [], |row| row.get(0))
            .unwrap() // allow-unwrap: test setup.
    }
    #[test]
    fn unspent_outputs_skip_spent_unconfirmed_op_return_and_zero_value() {
        let database = database_with_address(ADDRESS);
        let connection = database.connection().unwrap(); // allow-unwrap: test setup.
        connection
            .execute_batch(
                "INSERT INTO transactions (
                    id, address, txid, version, locktime, size, weight, fee,
                    confirmed, block_time
                 ) VALUES
                    (1, 'bc1qcostbasis', 'tx-one', 2, 0, 100, 400, 1000, 1, 1700000000),
                    (2, 'bc1qcostbasis', 'tx-pending', 2, 0, 100, 400, 1000, 0, NULL),
                    (3, 'bc1qcostbasis', 'tx-opreturn', 2, 0, 100, 400, 1000, 1, 1700000010);
                 INSERT INTO transaction_outputs (
                    transaction_id, output_index, scriptpubkey, scriptpubkey_asm,
                    scriptpubkey_type, scriptpubkey_address, value
                 ) VALUES
                    (1, 0, '0014abcd', 'asm', 'v0_p2wpkh', 'bc1qcostbasis', 5000),
                    (1, 1, '0014abcd', 'asm', 'v0_p2wpkh', 'bc1qcostbasis', 6000),
                    (1, 2, '6a00', 'asm', 'op_return', NULL, 0),
                    (1, 3, '0014abcd', 'asm', 'v0_p2wpkh', 'bc1qcostbasis', 0),
                    (2, 0, '0014abcd', 'asm', 'v0_p2wpkh', 'bc1qcostbasis', 7000),
                    (3, 0, '6a00', 'asm', 'op_return', 'bc1qcostbasis', 100);
                 INSERT INTO transaction_inputs (
                    transaction_id, input_index, prev_txid, prev_vout,
                    scriptsig, scriptsig_asm, is_coinbase, sequence
                 ) VALUES (3, 0, 'tx-one', 1, '', '', 0, 0);",
            )
            .unwrap(); // allow-unwrap: test setup.
        let transaction = connection.unchecked_transaction().unwrap(); // allow-unwrap: test setup.
        let outputs = unspent_outputs_tx(&transaction, AddressScopeFilter::All).unwrap(); // allow-unwrap: test setup.
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].txid, "tx-one");
        assert_eq!(outputs[0].sats, 5000);
    }
    #[test]
    fn load_lots_filters_scope_and_never_returns_withdrawal_rows() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: ADDRESS.to_string(),
                wallet_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qexchange".to_string(),
                exchange_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let account = exchange_repository::create_account(&database, "Test", Some(1)).unwrap(); // allow-unwrap: test setup.
        let connection = database.connection().unwrap(); // allow-unwrap: test setup.
        connection
            .execute(
                "INSERT INTO exchange_transactions (
                    id, exchange_id, fingerprint, timestamp, tx_type, amount_sats,
                    currency, raw_data, match_state, on_chain_txid, created_at, updated_at
                 ) VALUES
                    (1, ?1, 'buy', 100, 'buy', 200, 'BTC', '{}', 'unmatched', NULL, 1, 1),
                    (2, ?1, 'withdrawal', 100, 'withdrawal', -50, 'BTC', '{}',
                     'hash_match', 'tx-dest', 1, 1)",
                [account.id],
            )
            .unwrap(); // allow-unwrap: test setup.
        connection
            .execute_batch(
                "INSERT INTO historical_prices (close_time, close, symbol)
                 VALUES (100, 10.0, 'USD');
                 INSERT INTO transactions (
                    id, address, txid, version, locktime, size, weight, fee,
                    confirmed, block_time
                 ) VALUES (1, 'bc1qcostbasis', 'tx-wallet', 2, 0, 100, 400, 1000, 1, 100);
                 INSERT INTO transaction_outputs (
                    transaction_id, output_index, scriptpubkey, scriptpubkey_asm,
                    scriptpubkey_type, scriptpubkey_address, value
                 ) VALUES (1, 0, '0014abcd', 'asm', 'v0_p2wpkh', 'bc1qcostbasis', 100);",
            )
            .unwrap(); // allow-unwrap: test setup.
        connection
            .execute(
                "UPDATE addresses SET exchange_balance_sats = 200 WHERE address = 'bc1qexchange'",
                [],
            )
            .unwrap(); // allow-unwrap: test setup.
        drop(connection);
        let all = load_lots(
            &database,
            &AddressCostBasisQuery {
                scope: AddressScopeFilter::All,
                currency: "USD".into(),
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(all.len(), 2);
        assert!(all
            .iter()
            .all(|row| row.scope != CostBasisScope::Withdrawal));
        let wallets = load_lots(
            &database,
            &AddressCostBasisQuery {
                scope: AddressScopeFilter::Wallets,
                currency: "USD".into(),
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(wallets.len(), 1);
        assert_eq!(wallets[0].owner_key, ADDRESS);
        let exchanges = load_lots(
            &database,
            &AddressCostBasisQuery {
                scope: AddressScopeFilter::Exchanges,
                currency: "USD".into(),
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(exchanges.len(), 1);
        assert_eq!(exchanges[0].owner_key, "1");
    }
    #[test]
    fn provider_lots_compute_fifo_and_short_lots() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qexchange".into(),
                exchange_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let account = exchange_repository::create_account(&database, "Test", Some(1)).unwrap(); // allow-unwrap: test setup.
        let write =
            |timestamp: i64, tx_type: ExchangeTxType, amount_sats: i64, fiat: Option<f64>| {
                exchange_repository::ExchangeTransactionWrite {
                    fingerprint: format!("{timestamp}-{}", tx_type.as_str()),
                    timestamp,
                    tx_type,
                    amount_sats,
                    currency: "BTC".into(),
                    fiat_amount: fiat,
                    fiat_currency: fiat.map(|_| "USD".into()),
                    fee: None,
                    fee_currency: None,
                    tx_hash: None,
                    description: None,
                    raw_data: BTreeMap::new(),
                    match_state: MatchState::Unmatched,
                    matched_tx_id: None,
                    on_chain_link: None,
                    is_manually_edited: false,
                    is_intentional_duplicate: false,
                }
            };
        exchange_repository::insert_imported_transactions(
            &database,
            account.id,
            &[
                write(1_000, ExchangeTxType::Buy, 100_000_000, Some(20_000.0)),
                write(2_000, ExchangeTxType::Buy, 100_000_000, Some(30_000.0)),
                write(3_000, ExchangeTxType::Sell, 100_000_000, None),
            ],
            3_000,
        )
        .unwrap(); // allow-unwrap: test setup.
        let query = AddressCostBasisQuery {
            scope: AddressScopeFilter::All,
            currency: "USD".into(),
        };
        let lots = load_lots(&database, &query).unwrap(); // allow-unwrap: test setup.
        assert_eq!(lots.len(), 1);
        assert_eq!(lots[0].sats, 100_000_000);
        assert!((lots[0].basis_usd.unwrap() - 30_000.0).abs() < 1e-9); // allow-unwrap: test setup.
        assert_eq!(
            count(
                &database,
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'table' AND name = 'cost_basis_lot'"
            ),
            0
        );
    }
    #[test]
    fn latest_price_at_or_before_reads_the_newest_close() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        price_repository::store_price(
            &database,
            &Price {
                symbol: "USD".into(),
                close_time: 100,
                close: 1.0,
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        price_repository::store_price(
            &database,
            &Price {
                symbol: "USD".into(),
                close_time: 300,
                close: 3.0,
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let latest = price_repository::latest_price_at_or_before(&database, "USD", 250).unwrap(); // allow-unwrap: test setup.
        assert_eq!(latest.map(|price| price.close), Some(1.0));
        assert_eq!(
            price_repository::latest_price_at_or_before(&database, "USD", 50)
                .unwrap() // allow-unwrap: test setup.
                .map(|price| price.close),
            None,
        );
    }
    fn output(address: &str, value: i64) -> TransactionOutput {
        TransactionOutput {
            scriptpubkey: "0014abcd".into(),
            scriptpubkey_asm: "asm".into(),
            scriptpubkey_type: "v0_p2wpkh".into(),
            scriptpubkey_address: Some(address.to_string()),
            value,
        }
    }
    fn record(txid: &str, block_time: i64, vout: Vec<TransactionOutput>) -> TransactionRecord {
        TransactionRecord {
            txid: txid.to_string(),
            version: 2,
            locktime: 0,
            vin: Vec::new(),
            vout,
            size: 100,
            weight: 400,
            fee: 0,
            status: TransactionStatus {
                confirmed: true,
                block_height: Some(1),
                block_hash: Some("block".into()),
                block_time: Some(block_time),
            },
        }
    }
    fn price_close(database: &Database, address: &str) -> Option<f64> {
        load_lots(
            database,
            &AddressCostBasisQuery {
                scope: AddressScopeFilter::All,
                currency: "USD".into(),
            },
        )
        .unwrap() // allow-unwrap: test setup.
        .into_iter()
        .find(|lot| lot.scope == CostBasisScope::Wallet && lot.owner_key == address)
        .and_then(|lot| lot.basis_usd)
    }
    #[test]
    fn price_edits_reprice_wallet_lots_and_deletion_clears_them() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qprice".into(),
                wallet_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let block_time = 10_000;
        price_repository::store_price(
            &database,
            &Price {
                symbol: "USD".into(),
                close_time: 9_900,
                close: 100.0,
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        transaction_repository::sync_transactions(
            &database,
            "bc1qprice",
            &[record(
                "tx-price",
                block_time,
                vec![output("bc1qprice", 100_000_000)],
            )],
            false,
        )
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(price_close(&database, "bc1qprice"), Some(100.0));
        price_repository::update_price(
            &database,
            &Price {
                symbol: "USD".into(),
                close_time: 9_900,
                close: 200.0,
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(price_close(&database, "bc1qprice"), Some(200.0));
        price_repository::delete_prices(&database, &[9_900]).unwrap(); // allow-unwrap: test setup.
        assert_eq!(price_close(&database, "bc1qprice"), None);
    }
    #[test]
    fn fiat_rate_edits_reprice_provider_lots_on_read() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qexch".into(),
                exchange_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let account = exchange_repository::create_account(&database, "Test", Some(1)).unwrap(); // allow-unwrap: test setup.
        let timestamp = 1_700_000_000;
        exchange_repository::insert_imported_transactions(
            &database,
            account.id,
            &[exchange_repository::ExchangeTransactionWrite {
                fingerprint: "buy-eur".into(),
                timestamp,
                tx_type: ExchangeTxType::Buy,
                amount_sats: 100_000_000,
                currency: "BTC".into(),
                fiat_amount: Some(1_000.0),
                fiat_currency: Some("EUR".into()),
                fee: None,
                fee_currency: None,
                tx_hash: None,
                description: None,
                raw_data: BTreeMap::new(),
                match_state: MatchState::Unmatched,
                matched_tx_id: None,
                on_chain_link: None,
                is_manually_edited: false,
                is_intentional_duplicate: false,
            }],
            1,
        )
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            load_lots(
                &database,
                &AddressCostBasisQuery {
                    scope: AddressScopeFilter::All,
                    currency: "USD".into(),
                }
            )
            .unwrap()[0] // allow-unwrap: test setup.
                .basis_usd,
            None
        );
        let date = civil_time::format_date(timestamp);
        rate_repository::upsert_rate(&database, "EUR", "USD", &date, 1.1, 0).unwrap(); // allow-unwrap: test setup.
        let lots = load_lots(
            &database,
            &AddressCostBasisQuery {
                scope: AddressScopeFilter::All,
                currency: "USD".into(),
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        assert!((lots[0].basis_usd.unwrap() - 1_100.0).abs() < 1e-9); // allow-unwrap: test setup.
        rate_repository::upsert_rate(&database, "EUR", "USD", &date, 1.2, 0).unwrap(); // allow-unwrap: test setup.
        let lots = load_lots(
            &database,
            &AddressCostBasisQuery {
                scope: AddressScopeFilter::All,
                currency: "USD".into(),
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        assert!((lots[0].basis_usd.unwrap() - 1_200.0).abs() < 1e-9); // allow-unwrap: test setup.
    }
    #[test]
    fn linked_withdrawal_assigns_the_oldest_lot_to_the_wallet_output() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        for (address, exchange_id) in [("bc1qdest", None), ("bc1qexch", Some(1))] {
            address_repository::insert_address(
                &database,
                &StoredAddress {
                    address: address.into(),
                    exchange_id,
                    ..StoredAddress::default()
                },
            )
            .unwrap(); // allow-unwrap: test setup.
        }
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute_batch(
                "INSERT INTO transactions (
                    id, address, txid, version, locktime, size, weight, fee,
                    confirmed, block_time
                 ) VALUES (1, 'bc1qexch', 'tx-dest', 2, 0, 100, 400, 0, 1, 2000);
                 INSERT INTO transaction_outputs (
                    transaction_id, output_index, scriptpubkey, scriptpubkey_asm,
                    scriptpubkey_type, scriptpubkey_address, value
                 ) VALUES
                    (1, 0, '0014abcd', 'asm', 'v0_p2wpkh', 'bc1qdest', 25000000),
                    (1, 1, '0014abcd', 'asm', 'v0_p2wpkh', 'bc1qexch', 20000000);",
            )
            .unwrap(); // allow-unwrap: test setup.
        price_repository::store_price(
            &database,
            &Price {
                symbol: "USD".into(),
                close_time: 1_500,
                close: 25_000.0,
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let account = exchange_repository::create_account(&database, "Test", Some(1)).unwrap(); // allow-unwrap: test setup.
        let write = |timestamp: i64, tx_type: ExchangeTxType, amount: i64, fiat: Option<f64>| {
            exchange_repository::ExchangeTransactionWrite {
                fingerprint: format!("{timestamp}-{}", tx_type.as_str()),
                timestamp,
                tx_type,
                amount_sats: amount,
                currency: "BTC".into(),
                fiat_amount: fiat,
                fiat_currency: fiat.map(|_| "USD".into()),
                fee: None,
                fee_currency: None,
                tx_hash: None,
                description: None,
                raw_data: BTreeMap::new(),
                match_state: MatchState::Unmatched,
                matched_tx_id: None,
                on_chain_link: None,
                is_manually_edited: false,
                is_intentional_duplicate: false,
            }
        };
        let mut buy = write(1_000, ExchangeTxType::Buy, 100_000_000, Some(20_000.0));
        buy.match_state = MatchState::HashMatch;
        let mut withdrawal = write(2_000, ExchangeTxType::Withdrawal, -25_000_000, None);
        withdrawal.match_state = MatchState::HashMatch;
        withdrawal.on_chain_link = Some(OnChainLink {
            txid: "tx-dest".into(),
            local_addresses: vec!["bc1qdest".into()],
            source: OnChainLinkSource::Hash,
            linked_at: 2_000,
        });
        exchange_repository::insert_imported_transactions(
            &database,
            account.id,
            &[buy, withdrawal],
            2_000,
        )
        .unwrap(); // allow-unwrap: test setup.
        let all = load_lots(
            &database,
            &AddressCostBasisQuery {
                scope: AddressScopeFilter::All,
                currency: "USD".into(),
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let wallet = all
            .iter()
            .find(|lot| lot.scope == CostBasisScope::Wallet)
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(wallet.owner_key, "bc1qdest");
        assert_eq!(wallet.sats, 25_000_000);
        assert_eq!(wallet.source_kind, CostBasisSource::Withdrawal);
        assert_eq!(wallet.source_id, Some(withdrawal_id(&database)));
        assert_eq!(wallet.transaction_id, Some(1));
        assert_eq!(wallet.output_index, Some(0));
        assert!((wallet.basis_usd.unwrap() - 20_000.0).abs() < 1e-9); // allow-unwrap: test setup.
        let exchange = all
            .iter()
            .find(|lot| lot.scope == CostBasisScope::Exchange)
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(exchange.sats, 75_000_000);
        assert!((exchange.basis_usd.unwrap() - 20_000.0).abs() < 1e-9); // allow-unwrap: test setup.
        exchange_repository::delete_accounts(&database, &[account.id]).unwrap(); // allow-unwrap: test setup.
        let after_delete = load_lots(
            &database,
            &AddressCostBasisQuery {
                scope: AddressScopeFilter::All,
                currency: "USD".into(),
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        assert!(after_delete
            .iter()
            .all(|lot| lot.scope != CostBasisScope::Exchange));
        let wallet = after_delete
            .iter()
            .find(|lot| lot.scope == CostBasisScope::Wallet)
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(wallet.sats, 25_000_000);
        assert_eq!(wallet.source_kind, CostBasisSource::Price);
        assert_eq!(wallet.source_id, None);
        assert!((wallet.basis_usd.unwrap() - 25_000.0).abs() < 1e-9); // allow-unwrap: test setup.
    }
    fn withdrawal_id(database: &Database) -> i64 {
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .query_row(
                "SELECT id FROM exchange_transactions WHERE tx_type = 'withdrawal'",
                [],
                |row| row.get(0),
            )
            .unwrap() // allow-unwrap: test setup.
    }
    #[test]
    fn provider_fees_consume_fifo_and_capitalize_fiat_fees() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qexch".into(),
                exchange_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let account = exchange_repository::create_account(&database, "Test", Some(1)).unwrap(); // allow-unwrap: test setup.
        let write = |timestamp: i64,
                     amount_sats: i64,
                     fiat: f64,
                     fee: Option<f64>,
                     fee_currency: Option<&str>| {
            exchange_repository::ExchangeTransactionWrite {
                fingerprint: format!("buy-{timestamp}"),
                timestamp,
                tx_type: ExchangeTxType::Buy,
                amount_sats,
                currency: "BTC".into(),
                fiat_amount: Some(fiat),
                fiat_currency: Some("USD".into()),
                fee,
                fee_currency: fee_currency.map(str::to_string),
                tx_hash: None,
                description: None,
                raw_data: BTreeMap::new(),
                match_state: MatchState::Unmatched,
                matched_tx_id: None,
                on_chain_link: None,
                is_manually_edited: false,
                is_intentional_duplicate: false,
            }
        };
        exchange_repository::insert_imported_transactions(
            &database,
            account.id,
            &[
                write(1_000, 100_000_000, 20_000.0, Some(100.0), Some("USD")),
                write(2_000, 100_000_000, 30_000.0, Some(1_000_000.0), Some("BTC")),
            ],
            2_000,
        )
        .unwrap(); // allow-unwrap: test setup.
        let lots = load_lots(
            &database,
            &AddressCostBasisQuery {
                scope: AddressScopeFilter::All,
                currency: "USD".into(),
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(lots.len(), 2);
        assert_eq!(lots[0].sats, 99_000_000);
        assert!((lots[0].basis_usd.unwrap() - 20_100.0).abs() < 1e-9); // allow-unwrap: test setup.
        assert_eq!(lots[0].source_kind, CostBasisSource::Fiat);
        assert_eq!(lots[1].sats, 100_000_000);
        assert!((lots[1].basis_usd.unwrap() - 30_000.0).abs() < 1e-9); // allow-unwrap: test setup.
        let balance: i64 = database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .query_row(
                "SELECT exchange_balance_sats FROM addresses WHERE address = 'bc1qexch'",
                [],
                |row| row.get(0),
            )
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(balance, 199_000_000);
    }
    #[test]
    fn spending_transaction_removes_another_address_lot_and_deletion_restores_it() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        for address in ["bc1qa", "bc1qb"] {
            address_repository::insert_address(
                &database,
                &StoredAddress {
                    address: address.into(),
                    wallet_id: Some(1),
                    ..StoredAddress::default()
                },
            )
            .unwrap(); // allow-unwrap: test setup.
        }
        price_repository::store_price(
            &database,
            &Price {
                symbol: "USD".into(),
                close_time: 50,
                close: 100.0,
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        transaction_repository::sync_transactions(
            &database,
            "bc1qb",
            &[record("tx-receive", 100, vec![output("bc1qb", 10_000)])],
            false,
        )
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(price_close(&database, "bc1qb"), Some(100.0));
        let mut spend = record("tx-spend", 200, vec![output("bc1qa", 5_000)]);
        spend
            .vin
            .push(crate::domain::transaction::TransactionInput {
                txid: "tx-receive".into(),
                vout: 0,
                prevout: Some(output("bc1qb", 10_000)),
                scriptsig: String::new(),
                scriptsig_asm: String::new(),
                is_coinbase: false,
                sequence: 0,
            });
        transaction_repository::sync_transactions(
            &database,
            "bc1qa",
            std::slice::from_ref(&spend),
            false,
        )
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(price_close(&database, "bc1qb"), None);
        address_repository::delete_addresses(&database, &["bc1qa".to_string()]).unwrap(); // allow-unwrap: test setup.
        assert_eq!(price_close(&database, "bc1qb"), Some(100.0));
    }
}
