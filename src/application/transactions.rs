//! Transaction sync service: fetch and persist the transaction history of
//! stored addresses.
//!
//! Ordinary addresses are indexed by walking the mempool address history page
//! by page. Exchange addresses (`addresses.exchange_id`) skip the full history
//! walk: their histories are effectively unbounded, so only the transactions
//! that relate to the other known addresses in the database are mirrored. The
//! reverse search covers the whole exchange provider, not only the clicked
//! address, so relations stored under sibling provider addresses are found
//! too — see
//! `data::repositories::transactions::mirror_related_transactions_for_provider`.
use crate::application::addresses::listed_addresses_for_scope;
use crate::application::ProgressReporter;
use crate::clients::mempool::{
    bitcoin::types::Tx, config::MempoolConfig, error::MempoolError, Mempool,
};
use crate::data::repositories::{
    addresses as address_repository, transactions as transaction_repository,
};
use crate::data::{Database, DatabaseError};
use crate::domain::address::{AddressBulkTarget, StoredAddress};
use crate::domain::transaction::{
    TransactionInput, TransactionOutput, TransactionRecord, TransactionStatus,
    TransactionSyncBatchSummary, TransactionSyncFailure, TransactionSyncSummary,
};
use std::collections::HashSet;
use std::future::Future;
/// Failures of the transaction sync service.
#[derive(Debug, thiserror::Error)]
pub enum TransactionSyncError {
    #[error("Select at least one address.")]
    EmptySelection,
    #[error("The transaction has no Bitcoin address to store it under.")]
    NoAddress,
    #[error("address not found")]
    AddressNotFound,
    #[error("database access failed: {0}")]
    Database(#[from] DatabaseError),
    #[error("mempool request failed: {0}")]
    Mempool(#[from] MempoolError),
}
const MAX_ADDRESS_SYNC_PAGES: usize = 100;
const MAX_LINK_GAP_PAGES: usize = 100;
/// Facade over the transactions repository and the mempool client.
pub struct TransactionService {
    database: Database,
    mempool: Mempool,
    progress: ProgressReporter,
}
impl TransactionService {
    /// Connect the mempool client with the timeout used for sync walks.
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
            progress: ProgressReporter::none(),
        }
    }

    pub(crate) fn with_progress(mut self, progress: ProgressReporter) -> Self {
        self.progress = progress;
        self
    }
    /// Fetch and persist the transaction history for one stored address.
    ///
    /// Network I/O completes before the database transaction starts, so the
    /// connection lock is never held while waiting on the mempool API.
    ///
    /// Exchange-owned addresses do not walk the mempool history. Their sync
    /// is a reverse search over the transactions already stored for the
    /// other declared addresses and covers every address of the exchange
    /// provider, because only the provider's balance anchor is shown in the
    /// addresses table. The returned summary therefore carries the row that
    /// started the sync as `address` and provider-wide counts.
    ///
    /// Rate limiting is a pause, not a failure: the pages fetched before the
    /// limit are stored, the address is marked `tx_index_rate_limited`, and
    /// the next sync of such an address resumes the backward walk from its
    /// oldest indexed transaction instead of re-walking known history. A
    /// completed walk clears the mark.
    pub async fn sync_address_transactions(
        &self,
        address: &str,
    ) -> Result<TransactionSyncSummary, TransactionSyncError> {
        self.sync_address_transactions_with_progress(address, self.progress.clone())
            .await
    }

    async fn sync_address_transactions_with_progress(
        &self,
        address: &str,
        progress: ProgressReporter,
    ) -> Result<TransactionSyncSummary, TransactionSyncError> {
        let addresses = self.mempool.bitcoin.addresses.clone();
        let request_address = address.to_string();
        let page_source = move |after: Option<String>| {
            let addresses = addresses.clone();
            let request_address = request_address.clone();
            async move {
                addresses
                    .get_address_txs(&request_address, after.as_deref())
                    .await
            }
        };
        self.sync_address_transactions_with_pages(address, progress, page_source)
            .await
    }

    async fn sync_address_transactions_with_pages<F, Fut>(
        &self,
        address: &str,
        progress: ProgressReporter,
        mut page_source: F,
    ) -> Result<TransactionSyncSummary, TransactionSyncError>
    where
        F: FnMut(Option<String>) -> Fut,
        Fut: Future<Output = Result<Vec<Tx>, MempoolError>>,
    {
        let stored_address = address_repository::get_address(&self.database, address)?
            .ok_or(TransactionSyncError::AddressNotFound)?;
        if let Some(provider_id) = stored_address.exchange_id {
            progress.indeterminate();
            let mut summary =
                transaction_repository::mirror_related_transactions_for_provider_with_progress(
                    &self.database,
                    provider_id,
                    |processed, total| progress.determinate(processed, total),
                )?;
            let units = (summary.fetched as u64).max(1);
            progress.determinate(units, units);
            summary.address = address.to_string();
            return Ok(summary);
        }
        let after_txid = if stored_address.tx_index_rate_limited {
            transaction_repository::oldest_confirmed_txid(&self.database, address)?
        } else {
            None
        };
        let expected_total = expected_transaction_count(&stored_address);
        match expected_total {
            Some(total) => progress.determinate(0, total),
            None => progress.indeterminate(),
        }
        let (transactions, stop) = fetch_address_transactions_with(
            expected_total,
            &progress,
            &mut page_source,
            after_txid,
        )
        .await?;
        let fetched = transactions.len() as u64;
        if expected_total.is_none() {
            progress.determinate(fetched, fetched.saturating_add(1));
        }
        let records = transactions
            .iter()
            .map(transaction_record)
            .collect::<Vec<_>>();
        let mut summary = transaction_repository::sync_transactions(
            &self.database,
            address,
            &records,
            matches!(stop, FetchStop::PageLimit),
        )?;
        summary.rate_limited = matches!(stop, FetchStop::RateLimited);
        address_repository::set_tx_index_rate_limited(
            &self.database,
            address,
            summary.rate_limited,
        )?;
        let units = fetched.max(1);
        progress.determinate(units, units);
        Ok(summary)
    }
    /// Fetch one uncached transaction exactly and store it under its first
    /// valid output or previous-output address.
    pub async fn sync_exact_transaction(
        &self,
        txid: &str,
    ) -> Result<TransactionSyncSummary, TransactionSyncError> {
        let txid = crate::domain::exchange::matching::normalize_txid(txid)
            .ok_or(TransactionSyncError::NoAddress)?;
        self.progress.indeterminate();
        let transaction = self.mempool.bitcoin.transactions.get_tx(&txid).await?;
        let anchor = transaction_anchor(&transaction).ok_or(TransactionSyncError::NoAddress)?;
        address_repository::insert_address_if_missing(&self.database, &anchor)?;
        let record = transaction_record(&transaction);
        let summary = transaction_repository::sync_transactions(
            &self.database,
            &anchor,
            std::slice::from_ref(&record),
            false,
        )?;
        self.progress.determinate(1, 1);
        Ok(summary)
    }
    /// Height of the best-chain block nearest to `timestamp`.
    ///
    /// Ties choose the lower height. The search reads fifteen-block pages
    /// newest-first and never probes above the current tip.
    pub async fn nearest_block_height(&self, timestamp: i64) -> Result<i64, TransactionSyncError> {
        self.progress.indeterminate();
        let tip = self.mempool.bitcoin.blocks.get_blocks_tip_height().await?;
        let height = nearest_block_height_with(timestamp, tip, |height| async move {
            let page = self.mempool.bitcoin.blocks.get_blocks(Some(height)).await?;
            Ok(page
                .into_iter()
                .map(|block| (block.height, block.timestamp))
                .collect())
        })
        .await?;
        self.progress.determinate(1, 1);
        Ok(height)
    }
    /// Fetch the history of `address` and store the confirmed transactions
    /// whose block height falls inside the inclusive window.
    ///
    /// Walks newest-first and stops after a page whose oldest confirmed height
    /// precedes the window. Empty results insert no anchor address.
    pub async fn sync_address_window(
        &self,
        address: &str,
        from_height: i64,
        to_height: i64,
    ) -> Result<TransactionSyncSummary, TransactionSyncError> {
        let addresses = self.mempool.bitcoin.addresses.clone();
        let request_address = address.to_string();
        let page_source = move |after: Option<String>| {
            let addresses = addresses.clone();
            let request_address = request_address.clone();
            async move {
                addresses
                    .get_address_txs(&request_address, after.as_deref())
                    .await
            }
        };
        self.sync_address_window_with_pages(
            address,
            from_height,
            to_height,
            self.progress.clone(),
            page_source,
        )
        .await
    }

    async fn sync_address_window_with_pages<F, Fut>(
        &self,
        address: &str,
        from_height: i64,
        to_height: i64,
        progress: ProgressReporter,
        mut page_source: F,
    ) -> Result<TransactionSyncSummary, TransactionSyncError>
    where
        F: FnMut(Option<String>) -> Fut,
        Fut: Future<Output = Result<Vec<Tx>, MempoolError>>,
    {
        progress.indeterminate();
        let mut selected = Vec::new();
        let mut seen_txids = HashSet::new();
        let mut after_txid: Option<String> = None;
        let mut rate_limited = false;
        let mut more_may_exist = false;
        for _ in 0..MAX_LINK_GAP_PAGES {
            let page = match page_source(after_txid.clone()).await {
                Ok(page) => page,
                Err(MempoolError::RateLimited) => {
                    rate_limited = true;
                    break;
                }
                Err(error) => return Err(error.into()),
            };
            if page.is_empty() {
                more_may_exist = false;
                break;
            }
            let next_after_txid = page.last().map(|transaction| transaction.txid.clone());
            let oldest = collect_window_page(
                &page,
                from_height,
                to_height,
                &mut seen_txids,
                &mut selected,
            );
            if oldest.is_some_and(|height| height < from_height) || next_after_txid == after_txid {
                more_may_exist = false;
                break;
            }
            after_txid = next_after_txid;
            more_may_exist = true;
        }
        let truncated = more_may_exist && !rate_limited;
        if selected.is_empty() {
            progress.determinate(1, 1);
            return Ok(empty_window_summary(address));
        }
        let units = selected.len() as u64;
        progress.determinate(units, units.saturating_add(1));
        let anchor = selected
            .iter()
            .find_map(transaction_anchor)
            .ok_or(TransactionSyncError::NoAddress)?;
        address_repository::insert_address_if_missing(&self.database, &anchor)?;
        let records = selected.iter().map(transaction_record).collect::<Vec<_>>();
        let mut summary = transaction_repository::sync_transactions(
            &self.database,
            &anchor,
            &records,
            truncated,
        )?;
        summary.address = address.to_string();
        summary.rate_limited = rate_limited;
        progress.determinate(units, units);
        Ok(summary)
    }
    /// Sync the transaction histories of several stored addresses.
    ///
    /// This is the use case behind the addresses table's bulk sync action.
    /// The selection is sorted, deduplicated, and split into ordinary and
    /// exchange-owned addresses before any work starts; an empty selection
    /// is rejected. Exchange providers collapse to one sync because the
    /// reverse search covers all of their addresses. Ordinary addresses sync
    /// first because an exchange runs a reverse search over the transactions
    /// already stored for them, so the batch must never depend on the lexical
    /// order of the selection. The addresses sync sequentially so a batch
    /// never fans out concurrent mempool requests that would exhaust the
    /// provider's rate limit.
    ///
    /// Each address keeps its own database transaction: network I/O happens
    /// before the matching write, so the connection is never locked while
    /// waiting on the mempool API. A failing address is recorded in the
    /// summary's `failed` list and the batch continues with the remaining
    /// addresses, so one failure never discards their results.
    pub async fn sync_addresses_transactions(
        &self,
        target: &AddressBulkTarget,
    ) -> Result<TransactionSyncBatchSummary, TransactionSyncError> {
        let addresses = match target {
            AddressBulkTarget::Selection { addresses } => {
                let addresses = normalize_selection(addresses);
                if addresses.is_empty() {
                    return Err(TransactionSyncError::EmptySelection);
                }
                addresses
            }
            AddressBulkTarget::All { scope } => {
                normalize_selection(&listed_addresses_for_scope(&self.database, *scope)?)
            }
        };
        if addresses.is_empty() {
            return Ok(TransactionSyncBatchSummary::default());
        }
        let (ordinary, exchanges) = partition_by_exchange_ownership(&self.database, &addresses)?;
        let total = (ordinary.len() + exchanges.len()) as u64;
        self.progress.determinate(0, total);
        let mut completed = 0u64;
        let mut summary = TransactionSyncBatchSummary::default();
        for address in ordinary.iter().chain(exchanges.iter()) {
            match self
                .sync_address_transactions_with_progress(address, ProgressReporter::none())
                .await
            {
                Ok(result) => summary.synced.push(result),
                Err(error) => summary.failed.push(TransactionSyncFailure {
                    address: address.clone(),
                    error: error.to_string(),
                }),
            }
            completed += 1;
            if completed < total {
                self.progress.determinate(completed, total);
            }
        }
        self.progress.determinate(total, total);
        Ok(summary)
    }
}
/// Expected history size from the stored mempool address stats, when known.
fn expected_transaction_count(address: &StoredAddress) -> Option<u64> {
    let confirmed = address.chain_tx_count.max(0) as u64;
    let pending = address.mempool_tx_count.max(0) as u64;
    let total = confirmed + pending;
    (total > 0).then_some(total)
}
/// Read every transaction page exposed by the mempool address endpoint,
/// optionally resuming from `after_txid`.
///
/// The endpoint returns a bounded first page and accepts the last seen
/// txid as `after_txid`. A seen-txid set protects against an API that
/// repeats mempool transactions on later pages or ignores the cursor.
/// A rate-limited response ends the walk without discarding the pages
/// already fetched, so the caller can persist the progress.
async fn fetch_address_transactions_with<F, Fut>(
    expected_total: Option<u64>,
    progress: &ProgressReporter,
    page_source: &mut F,
    after_txid: Option<String>,
) -> Result<(Vec<Tx>, FetchStop), MempoolError>
where
    F: FnMut(Option<String>) -> Fut,
    Fut: Future<Output = Result<Vec<Tx>, MempoolError>>,
{
    let mut transactions = Vec::new();
    let mut seen_txids = HashSet::new();
    let mut after_txid = after_txid;
    for _ in 0..MAX_ADDRESS_SYNC_PAGES {
        let page = match page_source(after_txid.clone()).await {
            Ok(page) => page,
            Err(MempoolError::RateLimited) => {
                return Ok((transactions, FetchStop::RateLimited));
            }
            Err(error) => return Err(error),
        };
        if page.is_empty() {
            return Ok((transactions, FetchStop::Complete));
        }
        let next_after_txid = page.last().map(|transaction| transaction.txid.clone());
        let mut found_new_transaction = false;
        for transaction in page {
            if seen_txids.insert(transaction.txid.clone()) {
                transactions.push(transaction);
                found_new_transaction = true;
            }
        }
        let processed = transactions.len() as u64;
        match expected_total {
            Some(total) => {
                let total = total.max(processed.saturating_add(1));
                progress.determinate(processed, total);
            }
            None => progress.indeterminate(),
        }
        if !found_new_transaction {
            return Ok((transactions, FetchStop::Complete));
        }
        if next_after_txid == after_txid {
            return Ok((transactions, FetchStop::Complete));
        }
        after_txid = next_after_txid;
    }
    Ok((transactions, FetchStop::PageLimit))
}
/// Map one mempool transaction into the persisted domain record.
pub(crate) fn transaction_record(transaction: &Tx) -> TransactionRecord {
    fn output(value: &crate::clients::mempool::bitcoin::types::Vout) -> TransactionOutput {
        TransactionOutput {
            scriptpubkey: value.scriptpubkey.clone(),
            scriptpubkey_asm: value.scriptpubkey_asm.clone(),
            scriptpubkey_type: value.scriptpubkey_type.clone(),
            scriptpubkey_address: value.scriptpubkey_address.clone(),
            value: value.value,
        }
    }
    TransactionRecord {
        txid: transaction.txid.clone(),
        version: transaction.version,
        locktime: transaction.locktime,
        vin: transaction
            .vin
            .iter()
            .map(|input| TransactionInput {
                txid: input.txid.clone(),
                vout: input.vout,
                prevout: input.prevout.as_ref().map(output),
                scriptsig: input.scriptsig.clone(),
                scriptsig_asm: input.scriptsig_asm.clone(),
                is_coinbase: input.is_coinbase,
                sequence: input.sequence,
            })
            .collect(),
        vout: transaction.vout.iter().map(output).collect(),
        size: transaction.size,
        weight: transaction.weight,
        fee: transaction.fee,
        status: TransactionStatus {
            confirmed: transaction.status.confirmed,
            block_height: transaction.status.block_height,
            block_hash: transaction.status.block_hash.clone(),
            block_time: transaction.status.block_time,
        },
    }
}
/// First checksum-valid output address of a transaction, then its first valid
/// previous-output address.
fn transaction_anchor(transaction: &Tx) -> Option<String> {
    transaction
        .vout
        .iter()
        .filter_map(|output| output.scriptpubkey_address.as_deref())
        .find_map(validate_address)
        .or_else(|| {
            transaction
                .vin
                .iter()
                .filter_map(|input| input.prevout.as_ref()?.scriptpubkey_address.as_deref())
                .find_map(validate_address)
        })
}
fn validate_address(address: &str) -> Option<String> {
    crate::domain::address::validate_bitcoin_address(address).ok()
}
/// The block before and after `center`, clamped at genesis.
///
/// The upper side needs no tip clamp: one past the tip simply matches no
/// indexed transaction.
pub(crate) fn block_window(center: i64) -> (i64, i64) {
    (center.saturating_sub(1).max(0), center.saturating_add(1))
}
/// Highest best-chain height whose block time is at or before `timestamp`.
///
/// `page_at` returns a newest-first page of `(height, timestamp)` pairs. The
/// search never leaves `0..=tip`; a timestamp before genesis resolves to `0`.
async fn block_at_or_before_with<F, Fut>(
    timestamp: i64,
    tip: i64,
    mut page_at: F,
) -> Result<i64, TransactionSyncError>
where
    F: FnMut(i64) -> Fut,
    Fut: Future<Output = Result<Vec<(i64, i64)>, TransactionSyncError>>,
{
    let mut low = 0;
    let mut high = tip;
    while low < high {
        let mid = low + (high - low + 1) / 2;
        let mut page = page_at(mid)
            .await?
            .into_iter()
            .filter(|(height, _)| *height >= low && *height <= high)
            .collect::<Vec<_>>();
        page.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        let Some(&(newest_height, newest_time)) = page.first() else {
            high = mid.saturating_sub(1);
            continue;
        };
        let oldest_time = page.last().map_or(newest_time, |(_, time)| *time);
        if timestamp >= newest_time {
            low = newest_height;
        } else if timestamp < oldest_time {
            let oldest_height = page.last().map_or(newest_height, |(height, _)| *height);
            high = oldest_height.saturating_sub(1);
        } else if let Some((height, _)) = page.iter().find(|(_, time)| *time <= timestamp) {
            return Ok(*height);
        } else {
            high = mid.saturating_sub(1);
        }
    }
    Ok(low)
}
/// Best-chain block nearest to `timestamp`; ties choose the lower height.
async fn nearest_block_height_with<F, Fut>(
    timestamp: i64,
    tip: i64,
    mut page_at: F,
) -> Result<i64, TransactionSyncError>
where
    F: FnMut(i64) -> Fut,
    Fut: Future<Output = Result<Vec<(i64, i64)>, TransactionSyncError>>,
{
    let floor = block_at_or_before_with(timestamp, tip, &mut page_at).await?;
    if floor >= tip {
        return Ok(floor);
    }
    let floor_time = page_at(floor)
        .await?
        .iter()
        .find(|(height, _)| *height == floor)
        .map(|(_, time)| *time);
    let Some(floor_time) = floor_time else {
        return Ok(floor);
    };
    let Some(&(after_height, after_time)) = page_at(floor.saturating_add(1))
        .await?
        .iter()
        .find(|(height, _)| *height > floor)
    else {
        return Ok(floor);
    };
    if timestamp.saturating_sub(floor_time) <= after_time.saturating_sub(timestamp) {
        Ok(floor)
    } else {
        Ok(after_height)
    }
}
/// Add the confirmed page rows inside the inclusive height window to
/// `selected`, once per txid, and return the page's oldest confirmed height.
///
/// The oldest height drives the backward walk: a page below the window means
/// later pages cannot contain an in-window row.
fn collect_window_page(
    page: &[Tx],
    from_height: i64,
    to_height: i64,
    seen: &mut HashSet<String>,
    selected: &mut Vec<Tx>,
) -> Option<i64> {
    let mut oldest = None;
    for transaction in page {
        let Some(block_height) = transaction.status.block_height else {
            continue;
        };
        if !transaction.status.confirmed {
            continue;
        }
        oldest = Some(oldest.map_or(block_height, |current: i64| current.min(block_height)));
        if block_height >= from_height
            && block_height <= to_height
            && seen.insert(transaction.txid.clone())
        {
            selected.push(transaction.clone());
        }
    }
    oldest
}
fn empty_window_summary(address: &str) -> TransactionSyncSummary {
    TransactionSyncSummary {
        address: address.to_string(),
        fetched: 0,
        inserted: 0,
        stored: 0,
        truncated: false,
        rate_limited: false,
    }
}
/// Normalize a bulk selection: duplicate addresses collapse to one sync and
/// sorting makes the order deterministic even though the UI selection set
/// has no order.
fn normalize_selection(addresses: &[String]) -> Vec<String> {
    let mut addresses = addresses.to_vec();
    addresses.sort();
    addresses.dedup();
    addresses
}
/// Split a bulk selection into ordinary addresses and exchange-owned
/// addresses.
///
/// Ordinary addresses are indexed by walking their mempool history, while an
/// exchange address is mirrored from the transactions already stored for the
/// other addresses. Running the ordinary addresses first lets the exchange
/// reverse search see their freshly indexed transactions in the same batch.
/// Only the first selected address of each exchange provider is kept because
/// the provider-wide reverse search covers the rest. Addresses missing from
/// the store count as ordinary so their sync reports the not-found failure.
fn partition_by_exchange_ownership(
    database: &Database,
    addresses: &[String],
) -> Result<(Vec<String>, Vec<String>), TransactionSyncError> {
    let mut ordinary = Vec::new();
    let mut exchanges = Vec::new();
    let mut seen_providers = HashSet::new();
    for address in addresses {
        let exchange_id = address_repository::get_address(database, address)?
            .and_then(|stored| stored.exchange_id);
        match exchange_id {
            Some(provider_id) => {
                if seen_providers.insert(provider_id) {
                    exchanges.push(address.clone());
                }
            }
            None => ordinary.push(address.clone()),
        }
    }
    Ok((ordinary, exchanges))
}
/// Why a transaction history walk stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FetchStop {
    /// The API had no more pages (or repeated itself): the stored history
    /// now covers the address completely.
    Complete,
    /// The page limit `MAX_ADDRESS_SYNC_PAGES` was reached; more history
    /// may remain.
    PageLimit,
    /// The API answered 429; the walk can resume later from the oldest
    /// indexed transaction.
    RateLimited,
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::address::StoredAddress;
    use crate::domain::ProgressUpdate;
    use std::sync::{Arc, Mutex};
    /// Drive a future to completion without an async runtime. The empty
    /// selection resolves before any network request is started.
    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        use std::task::{Context, RawWaker, RawWakerVTable, Waker};
        fn raw_waker() -> RawWaker {
            fn clone(_: *const ()) -> RawWaker {
                raw_waker()
            }
            fn noop(_: *const ()) {}
            static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
            RawWaker::new(std::ptr::null(), &VTABLE)
        }
        // SAFETY: the vtable functions are static and the data pointer is null.
        let waker = unsafe { Waker::from_raw(raw_waker()) };
        let mut context = Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        match future.as_mut().poll(&mut context) {
            std::task::Poll::Ready(output) => output,
            std::task::Poll::Pending => panic!("test future unexpectedly yielded"),
        }
    }
    fn collecting_reporter() -> (ProgressReporter, Arc<Mutex<Vec<ProgressUpdate>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let reporter = ProgressReporter::new(move |update| {
            sink.lock().unwrap().push(update); // allow-unwrap: test setup.
        });
        (reporter, seen)
    }
    fn progress_updates(seen: &Arc<Mutex<Vec<ProgressUpdate>>>) -> Vec<ProgressUpdate> {
        seen.lock().unwrap().clone() // allow-unwrap: test setup.
    }
    fn insert_stored(
        database: &Database,
        address: &str,
        exchange_id: Option<i64>,
        chain_tx_count: i64,
    ) {
        address_repository::insert_address(
            database,
            &StoredAddress {
                address: address.to_string(),
                exchange_id,
                chain_tx_count,
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
    }
    fn page_tx(txid: &str, block_height: Option<i64>, confirmed: bool) -> Tx {
        Tx {
            txid: txid.to_string(),
            version: 2,
            locktime: 0,
            vin: Vec::new(),
            vout: Vec::new(),
            size: 100,
            weight: 400,
            fee: 250,
            status: crate::clients::mempool::bitcoin::types::TxStatus {
                confirmed,
                block_height,
                block_hash: block_height.map(|height| format!("block-{height}")),
                block_time: block_height.map(|height| height * 600),
            },
        }
    }
    fn selected_txids(page: &[Tx], from: i64, to: i64) -> (Vec<String>, Option<i64>) {
        let mut seen = HashSet::new();
        let mut selected = Vec::new();
        let oldest = collect_window_page(page, from, to, &mut seen, &mut selected);
        (
            selected
                .iter()
                .map(|transaction| transaction.txid.clone())
                .collect(),
            oldest,
        )
    }
    #[test]
    fn window_selection_is_inclusive_and_ignores_unconfirmed_rows() {
        let page = vec![
            page_tx("before", Some(99), true),
            page_tx("lower", Some(100), true),
            page_tx("upper", Some(102), true),
            page_tx("pending", None, false),
            page_tx("no-height", None, true),
            page_tx("after", Some(103), true),
        ];
        assert_eq!(
            selected_txids(&page, 100, 102).0,
            ["lower".to_string(), "upper".to_string()],
        );
    }
    #[test]
    fn window_selection_reports_the_oldest_confirmed_height_and_dedupes() {
        let page = vec![
            page_tx("newer", Some(101), true),
            page_tx("older", Some(99), true),
            page_tx("newer", Some(101), true),
        ];
        let (selected, oldest) = selected_txids(&page, 100, 102);
        assert_eq!(selected, ["newer".to_string()]);
        assert_eq!(oldest, Some(99));
    }
    #[test]
    fn pending_only_pages_do_not_close_the_window_walk() {
        let page = vec![page_tx("pending", None, false)];
        assert_eq!(selected_txids(&page, 100, 102), (Vec::new(), None));
    }
    #[test]
    fn block_window_clamps_only_at_genesis() {
        assert_eq!(block_window(0), (0, 1));
        assert_eq!(block_window(1), (0, 2));
        assert_eq!(block_window(100), (99, 101));
    }
    fn chain_page(chain: &[(i64, i64)], height: i64) -> Vec<(i64, i64)> {
        let mut page = chain
            .iter()
            .copied()
            .filter(|(candidate, _)| {
                *candidate <= height && *candidate >= height.saturating_sub(14)
            })
            .collect::<Vec<_>>();
        page.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        page
    }
    fn uniform_chain(tip: i64) -> Vec<(i64, i64)> {
        (0..=tip).map(|height| (height, height * 600)).collect()
    }
    #[test]
    fn block_search_finds_the_floor_with_bounded_probes() {
        let chain = uniform_chain(100);
        let calls = std::cell::Cell::new(0);
        let floor = block_on(block_at_or_before_with(55 * 600 + 300, 100, |height| {
            calls.set(calls.get() + 1);
            let page = chain_page(&chain, height);
            async move { Ok(page) }
        }));
        assert_eq!(floor.unwrap(), 55); // allow-unwrap: test setup.
        assert!(calls.get() <= 9);
    }
    #[test]
    fn block_search_clamps_at_genesis_and_the_tip() {
        let chain = uniform_chain(100);
        let before = block_on(block_at_or_before_with(-600, 100, |height| {
            let page = chain_page(&chain, height);
            async move { Ok(page) }
        }));
        assert_eq!(before.unwrap(), 0); // allow-unwrap: test setup.
        let after = block_on(block_at_or_before_with(200 * 600, 100, |height| {
            let page = chain_page(&chain, height);
            async move { Ok(page) }
        }));
        assert_eq!(after.unwrap(), 100); // allow-unwrap: test setup.
    }
    #[test]
    fn nearest_block_prefers_the_lower_height_on_a_tie() {
        let chain = uniform_chain(100);
        let tie = block_on(nearest_block_height_with(55 * 600 + 300, 100, |height| {
            let page = chain_page(&chain, height);
            async move { Ok(page) }
        }));
        assert_eq!(tie.unwrap(), 55); // allow-unwrap: test setup.
        let later = block_on(nearest_block_height_with(55 * 600 + 301, 100, |height| {
            let page = chain_page(&chain, height);
            async move { Ok(page) }
        }));
        assert_eq!(later.unwrap(), 56); // allow-unwrap: test setup.
        let before = block_on(nearest_block_height_with(-600, 100, |height| {
            let page = chain_page(&chain, height);
            async move { Ok(page) }
        }));
        assert_eq!(before.unwrap(), 0); // allow-unwrap: test setup.
        let after = block_on(nearest_block_height_with(200 * 600, 100, |height| {
            let page = chain_page(&chain, height);
            async move { Ok(page) }
        }));
        assert_eq!(after.unwrap(), 100); // allow-unwrap: test setup.
    }
    #[test]
    fn nearest_block_search_propagates_a_rate_limit() {
        let result = block_on(nearest_block_height_with(1_000, 100, |_| async {
            Err(TransactionSyncError::Mempool(MempoolError::RateLimited))
        }));
        assert!(matches!(
            result,
            Err(TransactionSyncError::Mempool(MempoolError::RateLimited))
        ));
    }
    #[test]
    fn bulk_selection_is_sorted_and_deduplicated() {
        let selection = vec![
            "bc1qsecond".to_string(),
            "bc1qfirst".to_string(),
            "bc1qsecond".to_string(),
        ];
        assert_eq!(
            normalize_selection(&selection),
            vec!["bc1qfirst".to_string(), "bc1qsecond".to_string()],
        );
        assert!(normalize_selection(&[]).is_empty());
    }
    #[test]
    fn sync_all_with_no_matches_returns_empty_summary() {
        let service = TransactionService::connect(Database::open_in_memory().unwrap()); // allow-unwrap: test setup.
        let summary = block_on(
            service.sync_addresses_transactions(&AddressBulkTarget::All {
                scope: crate::domain::address::AddressScopeFilter::Wallets,
            }),
        )
        .unwrap(); // allow-unwrap: test setup.
        assert!(summary.synced.is_empty());
        assert!(summary.failed.is_empty());
    }
    #[test]
    fn bulk_sync_rejects_an_empty_selection() {
        let service = TransactionService::connect(Database::open_in_memory().unwrap());
        let result = block_on(
            service.sync_addresses_transactions(&AddressBulkTarget::Selection {
                addresses: Vec::new(),
            }),
        );
        assert!(matches!(result, Err(TransactionSyncError::EmptySelection)));
    }
    #[test]
    fn bulk_selection_syncs_exchange_addresses_after_ordinary_ones() {
        let database = Database::open_in_memory().unwrap();
        for entity in [
            StoredAddress {
                address: "bc1qwallet".to_string(),
                ..StoredAddress::default()
            },
            StoredAddress {
                address: "bc1qexchange".to_string(),
                exchange_id: Some(1),
                ..StoredAddress::default()
            },
            StoredAddress {
                address: "bc1qexchange2".to_string(),
                exchange_id: Some(1),
                ..StoredAddress::default()
            },
            StoredAddress {
                address: "bc1qexchangethird".to_string(),
                exchange_id: Some(2),
                ..StoredAddress::default()
            },
        ] {
            address_repository::insert_address(&database, &entity).unwrap();
        }
        let selection = vec![
            "bc1qexchange".to_string(),
            "bc1qexchange2".to_string(),
            "bc1qexchangethird".to_string(),
            "bc1qwallet".to_string(),
        ];
        let (ordinary, exchanges) = partition_by_exchange_ownership(&database, &selection).unwrap();
        assert_eq!(ordinary, vec!["bc1qwallet"]);
        assert_eq!(exchanges, vec!["bc1qexchange", "bc1qexchangethird"]);
        let missing = vec!["bc1qmissing".to_string()];
        let (ordinary, exchanges) = partition_by_exchange_ownership(&database, &missing).unwrap();
        assert_eq!(ordinary, vec!["bc1qmissing"]);
        assert!(exchanges.is_empty());
    }
    fn insert_wallet_transaction(
        database: &Database,
        address: &str,
        txid: &str,
        output_address: &str,
    ) {
        transaction_repository::insert_wallet_transaction(database, address, txid, output_address)
            .unwrap(); // allow-unwrap: test setup.
    }
    fn stored_txids_for(database: &Database, address: &str) -> Vec<String> {
        transaction_repository::stored_txids(database, address).unwrap() // allow-unwrap: test setup.
    }
    #[test]
    fn exchange_sync_covers_every_address_of_the_provider() {
        let database = Database::open_in_memory().unwrap();
        for entity in [
            StoredAddress {
                address: "bc1qwallet".to_string(),
                ..StoredAddress::default()
            },
            StoredAddress {
                address: "bc1qexchangeanchor".to_string(),
                exchange_id: Some(1),
                ..StoredAddress::default()
            },
            StoredAddress {
                address: "bc1qexchangesibling".to_string(),
                exchange_id: Some(1),
                ..StoredAddress::default()
            },
            StoredAddress {
                address: "bc1qexchangeother".to_string(),
                exchange_id: Some(2),
                ..StoredAddress::default()
            },
        ] {
            address_repository::insert_address(&database, &entity).unwrap();
        }
        address_repository::set_tx_index_rate_limited(&database, "bc1qexchangeanchor", true)
            .unwrap();
        address_repository::set_tx_index_rate_limited(&database, "bc1qexchangesibling", true)
            .unwrap();
        insert_wallet_transaction(&database, "bc1qwallet", "tx-related", "bc1qexchangesibling");
        insert_wallet_transaction(
            &database,
            "bc1qwallet",
            "tx-other-provider",
            "bc1qexchangeother",
        );
        let service = TransactionService::connect(database.clone());
        let summary = block_on(service.sync_address_transactions("bc1qexchangeanchor")).unwrap();
        assert_eq!(summary.address, "bc1qexchangeanchor");
        assert_eq!(summary.fetched, 1);
        assert_eq!(summary.inserted, 1);
        assert_eq!(summary.stored, 1);
        assert_eq!(
            stored_txids_for(&database, "bc1qexchangesibling"),
            ["tx-related"]
        );
        assert!(stored_txids_for(&database, "bc1qexchangeanchor").is_empty());
        assert!(stored_txids_for(&database, "bc1qexchangeother").is_empty());
        for address in ["bc1qexchangeanchor", "bc1qexchangesibling"] {
            assert!(
                !address_repository::get_address(&database, address)
                    .unwrap()
                    .unwrap()
                    .tx_index_rate_limited,
            );
        }
    }
    #[test]
    fn address_sync_reports_page_increments_and_final_store_completion() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        insert_stored(&database, "bc1qwallet", None, 2);
        let (reporter, seen) = collecting_reporter();
        let service = TransactionService::connect(database);
        let mut pages = vec![
            vec![
                page_tx("tx-one", Some(1), true),
                page_tx("tx-two", Some(2), true),
            ],
            Vec::new(),
        ]
        .into_iter();
        let source = move |_: Option<String>| {
            let page = pages.next().unwrap_or_default();
            async move { Ok(page) }
        };
        let summary =
            block_on(service.sync_address_transactions_with_pages("bc1qwallet", reporter, source))
                .unwrap(); // allow-unwrap: test setup.
        assert_eq!(summary.fetched, 2);
        assert_eq!(summary.inserted, 2);
        assert_eq!(summary.stored, 2);
        assert_eq!(
            progress_updates(&seen),
            vec![
                ProgressUpdate::determinate(0, 2),
                ProgressUpdate::determinate(2, 3),
                ProgressUpdate::determinate(2, 2),
            ]
        );
    }
    #[test]
    fn address_sync_rate_limit_keeps_partial_summary_and_finishes_progress() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        insert_stored(&database, "bc1qwallet", None, 5);
        let (reporter, seen) = collecting_reporter();
        let service = TransactionService::connect(database.clone());
        let mut calls = 0;
        let source = move |_: Option<String>| {
            calls += 1;
            let result = if calls == 1 {
                Ok(vec![page_tx("tx-one", Some(1), true)])
            } else {
                Err(MempoolError::RateLimited)
            };
            async move { result }
        };
        let summary =
            block_on(service.sync_address_transactions_with_pages("bc1qwallet", reporter, source))
                .unwrap(); // allow-unwrap: test setup.
        assert_eq!(summary.fetched, 1);
        assert_eq!(summary.stored, 1);
        assert!(summary.rate_limited);
        assert!(
            address_repository::get_address(&database, "bc1qwallet")
                .unwrap() // allow-unwrap: test setup.
                .unwrap() // allow-unwrap: test setup.
                .tx_index_rate_limited
        );
        assert_eq!(
            progress_updates(&seen),
            vec![
                ProgressUpdate::determinate(0, 5),
                ProgressUpdate::determinate(1, 5),
                ProgressUpdate::determinate(1, 1),
            ]
        );
    }
    #[test]
    fn address_sync_unknown_stats_stays_indeterminate_until_counts_are_known() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        insert_stored(&database, "bc1qwallet", None, 0);
        let (reporter, seen) = collecting_reporter();
        let service = TransactionService::connect(database);
        let mut pages = vec![vec![page_tx("tx-one", Some(1), true)], Vec::new()].into_iter();
        let source = move |_: Option<String>| {
            let page = pages.next().unwrap_or_default();
            async move { Ok(page) }
        };
        let summary =
            block_on(service.sync_address_transactions_with_pages("bc1qwallet", reporter, source))
                .unwrap(); // allow-unwrap: test setup.
        assert_eq!(summary.fetched, 1);
        let updates = progress_updates(&seen);
        assert_eq!(
            updates,
            vec![
                ProgressUpdate::indeterminate(),
                ProgressUpdate::indeterminate(),
                ProgressUpdate::determinate(1, 2),
                ProgressUpdate::determinate(1, 1),
            ]
        );
    }
    #[test]
    fn bulk_sync_reports_resolved_address_total_and_increments() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        for (address, exchange_id) in [("bc1qexchangea", 1), ("bc1qexchangeother", 2)] {
            insert_stored(&database, address, Some(exchange_id), 0);
        }
        let (reporter, seen) = collecting_reporter();
        let service = TransactionService::connect(database).with_progress(reporter);
        let summary = block_on(service.sync_addresses_transactions(
            &AddressBulkTarget::Selection {
                addresses: vec![
                    "bc1qexchangea".to_string(),
                    "bc1qexchangeother".to_string(),
                    "bc1qexchangea".to_string(),
                ],
            },
        ))
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(summary.synced.len(), 2);
        assert!(summary.failed.is_empty());
        assert_eq!(
            progress_updates(&seen),
            vec![
                ProgressUpdate::determinate(0, 2),
                ProgressUpdate::determinate(1, 2),
                ProgressUpdate::determinate(2, 2),
            ]
        );
    }
    #[test]
    fn exchange_mirror_reports_pair_increments_and_final_counts() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        insert_stored(&database, "bc1qwallet", None, 0);
        insert_stored(&database, "bc1qexchangeanchor", Some(1), 0);
        insert_stored(&database, "bc1qexchangesibling", Some(1), 0);
        insert_wallet_transaction(&database, "bc1qwallet", "tx-one", "bc1qexchangesibling");
        insert_wallet_transaction(&database, "bc1qwallet", "tx-two", "bc1qexchangesibling");
        let (reporter, seen) = collecting_reporter();
        let service = TransactionService::connect(database).with_progress(reporter);
        let summary = block_on(service.sync_address_transactions("bc1qexchangeanchor")).unwrap(); // allow-unwrap: test setup.
        assert_eq!(summary.fetched, 2);
        assert_eq!(summary.inserted, 2);
        assert_eq!(
            progress_updates(&seen),
            vec![
                ProgressUpdate::indeterminate(),
                ProgressUpdate::determinate(1, 2),
                ProgressUpdate::determinate(2, 2),
            ]
        );
    }
    #[test]
    fn window_sync_reports_indeterminate_walk_and_final_store_completion() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let (reporter, seen) = collecting_reporter();
        let service = TransactionService::connect(database);
        let mut calls = 0;
        let source = move |_: Option<String>| {
            calls += 1;
            let result = if calls == 1 {
                let mut tx = page_tx("tx-window", Some(101), true);
                tx.vout.push(crate::clients::mempool::bitcoin::types::Vout {
                    scriptpubkey: "0014abcd".to_string(),
                    scriptpubkey_asm: "OP_0 OP_PUSHBYTES_20 abcd".to_string(),
                    scriptpubkey_type: "v0_p2wpkh".to_string(),
                    scriptpubkey_address: Some(
                        "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq".to_string(),
                    ),
                    value: 1000,
                });
                Ok(vec![tx])
            } else {
                Err(MempoolError::RateLimited)
            };
            async move { result }
        };
        let summary = block_on(service.sync_address_window_with_pages(
            "bc1qwallet",
            100,
            102,
            reporter,
            source,
        ))
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(summary.address, "bc1qwallet");
        assert_eq!(summary.fetched, 1);
        assert_eq!(summary.inserted, 1);
        assert!(summary.rate_limited);
        assert_eq!(
            progress_updates(&seen),
            vec![
                ProgressUpdate::indeterminate(),
                ProgressUpdate::determinate(1, 2),
                ProgressUpdate::determinate(1, 1),
            ]
        );
    }
}
