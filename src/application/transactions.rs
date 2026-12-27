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
use crate::clients::mempool::{
    bitcoin::types::Tx, config::MempoolConfig, error::MempoolError, Mempool,
};
use crate::data::repositories::{
    addresses as address_repository, transactions as transaction_repository,
};
use crate::data::{Database, DatabaseError};
use crate::domain::address::AddressBulkTarget;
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
/// Allowance for block timestamps that are not strictly monotonic across
/// adjacent blocks when deciding that a page crossed below a time window.
const GAP_BLOCK_TIME_SKEW_SECONDS: i64 = 2 * 60 * 60;
/// Facade over the transactions repository and the mempool client.
pub struct TransactionService {
    database: Database,
    mempool: Mempool,
}
/// Outcome of walking one address history for a time window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AddressWindowSync {
    pub(crate) fetched: usize,
    pub(crate) inserted: usize,
    pub(crate) pages_used: usize,
    pub(crate) truncated: bool,
    pub(crate) rate_limited: bool,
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
        }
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
        let stored_address = address_repository::get_address(&self.database, address)?
            .ok_or(TransactionSyncError::AddressNotFound)?;
        if let Some(provider_id) = stored_address.exchange_id {
            let mut summary = transaction_repository::mirror_related_transactions_for_provider(
                &self.database,
                provider_id,
            )?;
            summary.address = address.to_string();
            return Ok(summary);
        }
        let after_txid = if stored_address.tx_index_rate_limited {
            transaction_repository::oldest_confirmed_txid(&self.database, address)?
        } else {
            None
        };
        let (transactions, stop) = self.fetch_address_transactions(address, after_txid).await?;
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
        let transaction = self.mempool.bitcoin.transactions.get_tx(&txid).await?;
        let anchor = transaction_anchor(&transaction).ok_or(TransactionSyncError::NoAddress)?;
        address_repository::insert_address_if_missing(&self.database, &anchor)?;
        transaction_repository::sync_transactions(
            &self.database,
            &anchor,
            std::slice::from_ref(&transaction_record(&transaction)),
            false,
        )
        .map_err(Into::into)
    }
    /// Fetch the history of `address` and cache confirmed transactions while
    /// scanning the inclusive `[from_time, to_time]` window.
    ///
    /// The first cursor comes from already cached transactions involving the
    /// address, so an interrupted walk resumes below the checked prefix
    /// instead of re-reading pages from the chain tip. Every confirmed
    /// transaction on each fetched page is persisted before the next request
    /// is issued; this makes every page a durable cache checkpoint. Pending
    /// rows are ignored.
    pub(crate) async fn sync_address_window(
        &self,
        address: &str,
        from_time: i64,
        to_time: i64,
        max_pages: usize,
    ) -> Result<AddressWindowSync, TransactionSyncError> {
        let mempool = self.mempool.clone();
        let address_owned = address.to_string();
        sync_address_window_with(
            &self.database,
            address,
            from_time,
            to_time,
            max_pages,
            move |cursor| {
                let mempool = mempool.clone();
                let address = address_owned.clone();
                async move {
                    mempool
                        .bitcoin
                        .addresses
                        .get_address_txs(&address, cursor.as_deref())
                        .await
                }
            },
        )
        .await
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
        let mut summary = TransactionSyncBatchSummary::default();
        for address in ordinary.iter().chain(exchanges.iter()) {
            match self.sync_address_transactions(address).await {
                Ok(result) => summary.synced.push(result),
                Err(error) => summary.failed.push(TransactionSyncFailure {
                    address: address.clone(),
                    error: error.to_string(),
                }),
            }
        }
        Ok(summary)
    }
    /// Read every transaction page exposed by the mempool address endpoint,
    /// optionally resuming from `after_txid`.
    ///
    /// The endpoint returns a bounded first page and accepts the last seen
    /// txid as `after_txid`. A seen-txid set protects against an API that
    /// repeats mempool transactions on later pages or ignores the cursor.
    /// A rate-limited response ends the walk without discarding the pages
    /// already fetched, so the caller can persist the progress.
    async fn fetch_address_transactions(
        &self,
        address: &str,
        after_txid: Option<String>,
    ) -> Result<(Vec<Tx>, FetchStop), MempoolError> {
        let mut transactions = Vec::new();
        let mut seen_txids = HashSet::new();
        let mut after_txid = after_txid;
        for _ in 0..MAX_ADDRESS_SYNC_PAGES {
            let page = match self
                .mempool
                .bitcoin
                .addresses
                .get_address_txs(address, after_txid.as_deref())
                .await
            {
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
}
async fn sync_address_window_with<F, Fut>(
    database: &Database,
    address: &str,
    from_time: i64,
    to_time: i64,
    max_pages: usize,
    mut fetch_page: F,
) -> Result<AddressWindowSync, TransactionSyncError>
where
    F: FnMut(Option<String>) -> Fut,
    Fut: Future<Output = Result<Vec<Tx>, MempoolError>>,
{
    let mut outcome = AddressWindowSync {
        fetched: 0,
        inserted: 0,
        pages_used: 0,
        truncated: false,
        rate_limited: false,
    };
    if max_pages == 0 {
        return Ok(outcome);
    }
    let mut cursor =
        transaction_repository::gap_window_cursor_txid(database, address, from_time, to_time)?;
    let mut seen_txids = HashSet::new();
    let mut reached_end = false;
    for _ in 0..max_pages {
        outcome.pages_used += 1;
        let page = match fetch_page(cursor.clone()).await {
            Ok(page) => page,
            Err(MempoolError::RateLimited) => {
                outcome.rate_limited = true;
                break;
            }
            Err(error) => return Err(error.into()),
        };
        if page.is_empty() {
            reached_end = true;
            break;
        }
        let next_after_txid = page.last().map(|transaction| transaction.txid.clone());
        let fresh_confirmed = page
            .iter()
            .filter(|transaction| transaction.status.confirmed)
            .filter(|transaction| seen_txids.insert(transaction.txid.clone()))
            .cloned()
            .collect::<Vec<_>>();
        if !fresh_confirmed.is_empty() {
            address_repository::insert_address_if_missing(database, address)?;
            let records = fresh_confirmed
                .iter()
                .map(transaction_record)
                .collect::<Vec<_>>();
            let summary =
                transaction_repository::sync_transactions(database, address, &records, false)?;
            outcome.fetched += summary.fetched;
            outcome.inserted += summary.inserted;
            let mut discovered = HashSet::new();
            for transaction in &fresh_confirmed {
                let Some(block_time) = transaction.status.block_time else {
                    continue;
                };
                if block_time < from_time || block_time > to_time {
                    continue;
                }
                for input in &transaction.vin {
                    let address = input
                        .prevout
                        .as_ref()
                        .and_then(|prevout| prevout.scriptpubkey_address.as_deref())
                        .and_then(validate_address);
                    if let Some(address) = address {
                        discovered.insert(address);
                    }
                }
                for output in &transaction.vout {
                    if output.scriptpubkey_type == "op_return" {
                        continue;
                    }
                    let address = output
                        .scriptpubkey_address
                        .as_deref()
                        .and_then(validate_address);
                    if let Some(address) = address {
                        discovered.insert(address);
                    }
                }
            }
            for address in discovered {
                address_repository::insert_address_if_missing(database, &address)?;
            }
        }
        let oldest = oldest_confirmed_block_time(&page);
        let repeated_cursor =
            next_after_txid.is_some() && next_after_txid.as_deref() == cursor.as_deref();
        if oldest.is_some_and(|time| time < from_time.saturating_sub(GAP_BLOCK_TIME_SKEW_SECONDS))
            || repeated_cursor
            || next_after_txid.is_none()
        {
            reached_end = true;
            break;
        }
        cursor = next_after_txid;
    }
    outcome.truncated = !reached_end && !outcome.rate_limited;
    Ok(outcome)
}
fn oldest_confirmed_block_time(page: &[Tx]) -> Option<i64> {
    page.iter()
        .filter(|transaction| transaction.status.confirmed)
        .filter_map(|transaction| transaction.status.block_time)
        .min()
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
    use std::cell::RefCell;
    use std::rc::Rc;
    /// Drive a future to completion without an async runtime when the test
    /// stub resolves immediately.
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
    const WALKED_ADDRESS: &str = "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq";
    const UNKNOWN_ADDRESS: &str = "1BoatSLRHtKNngkdXEeobR76b53LETtpyT";
    const UNKNOWN_ADDRESS_OUTSIDE: &str = "1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa";
    fn open_test_database() -> Database {
        Database::open_in_memory().unwrap() // allow-unwrap: test setup.
    }
    fn lookup_address(database: &Database, address: &str) -> Option<StoredAddress> {
        address_repository::get_address(database, address).unwrap() // allow-unwrap: test setup.
    }
    fn test_vout(
        address: Option<&str>,
        value: i64,
    ) -> crate::clients::mempool::bitcoin::types::Vout {
        crate::clients::mempool::bitcoin::types::Vout {
            scriptpubkey: "0014abcd".to_string(),
            scriptpubkey_asm: "OP_0 OP_PUSHBYTES_20 abcd".to_string(),
            scriptpubkey_type: "v0_p2wpkh".to_string(),
            scriptpubkey_address: address.map(str::to_string),
            value,
        }
    }
    fn window_tx(
        txid: &str,
        block_time: Option<i64>,
        confirmed: bool,
        input_address: Option<&str>,
        output_address: Option<&str>,
    ) -> Tx {
        Tx {
            txid: txid.to_string(),
            version: 2,
            locktime: 0,
            vin: vec![crate::clients::mempool::bitcoin::types::TxVin {
                txid: "previous-txid".to_string(),
                vout: 0,
                prevout: input_address.map(|address| test_vout(Some(address), 1_000)),
                scriptsig: String::new(),
                scriptsig_asm: String::new(),
                is_coinbase: false,
                sequence: 0xffff_ffff,
            }],
            vout: output_address
                .map(|address| vec![test_vout(Some(address), 600), test_vout(None, 300)])
                .unwrap_or_default(),
            size: 100,
            weight: 400,
            fee: 100,
            status: crate::clients::mempool::bitcoin::types::TxStatus {
                confirmed,
                block_height: block_time.map(|time| time / 600),
                block_hash: block_time.map(|time| format!("block-{time}")),
                block_time,
            },
        }
    }
    #[test]
    fn window_walk_persists_pages_and_resumes_from_the_cached_cursor() {
        let database = open_test_database();
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: WALKED_ADDRESS.to_string(),
                chain_tx_count: 7,
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let first = window_tx(
            "tx-first",
            Some(150_000),
            true,
            Some(UNKNOWN_ADDRESS),
            Some(WALKED_ADDRESS),
        );
        let pending = window_tx(
            "tx-pending",
            None,
            false,
            None,
            Some(UNKNOWN_ADDRESS_OUTSIDE),
        );
        let second = window_tx(
            "tx-second",
            Some(140_000),
            true,
            Some(WALKED_ADDRESS),
            Some(UNKNOWN_ADDRESS),
        );
        let below = window_tx(
            "tx-below",
            Some(90_000),
            true,
            None,
            Some(UNKNOWN_ADDRESS_OUTSIDE),
        );
        let received = Rc::new(RefCell::new(Vec::<Option<String>>::new()));
        let received_first = Rc::clone(&received);
        let first_page = vec![pending, first.clone()];
        let mut call = 0;
        let outcome = block_on(sync_address_window_with(
            &database,
            WALKED_ADDRESS,
            100_000,
            200_000,
            5,
            move |cursor| {
                received_first.borrow_mut().push(cursor.clone());
                call += 1;
                let response = if call == 1 {
                    Ok(first_page.clone())
                } else {
                    Err(MempoolError::RateLimited)
                };
                async move { response }
            },
        ))
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            received.borrow().as_slice(),
            [None, Some("tx-first".to_string())]
        );
        assert_eq!(outcome.pages_used, 2);
        assert!(outcome.rate_limited);
        assert!(!outcome.truncated);
        assert_eq!(outcome.fetched, 1);
        assert_eq!(outcome.inserted, 1);
        assert_eq!(stored_txids_for(&database, WALKED_ADDRESS), ["tx-first"]);
        assert_eq!(
            lookup_address(&database, UNKNOWN_ADDRESS).map(|address| address.chain_tx_count),
            Some(0),
        );
        assert_eq!(
            lookup_address(&database, WALKED_ADDRESS).map(|address| address.chain_tx_count),
            Some(7),
        );
        assert!(lookup_address(&database, UNKNOWN_ADDRESS_OUTSIDE).is_none());

        let received_second = Rc::new(RefCell::new(Vec::<Option<String>>::new()));
        let received_second_clone = Rc::clone(&received_second);
        let outcome = block_on(sync_address_window_with(
            &database,
            WALKED_ADDRESS,
            100_000,
            200_000,
            5,
            move |cursor| {
                received_second_clone.borrow_mut().push(cursor.clone());
                let response = match cursor.as_deref() {
                    Some("tx-first") => Ok(vec![second.clone()]),
                    Some("tx-second") => Ok(vec![below.clone()]),
                    other => panic!("unexpected cursor: {other:?}"),
                };
                async move { response }
            },
        ))
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            received_second.borrow().as_slice(),
            [Some("tx-first".to_string()), Some("tx-second".to_string())]
        );
        assert_eq!(outcome.pages_used, 2);
        assert!(!outcome.rate_limited);
        assert!(!outcome.truncated);
        assert_eq!(outcome.fetched, 2);
        assert_eq!(outcome.inserted, 2);
        assert_eq!(
            stored_txids_for(&database, WALKED_ADDRESS),
            ["tx-first", "tx-second", "tx-below"]
        );
        assert!(lookup_address(&database, UNKNOWN_ADDRESS_OUTSIDE).is_none());
    }
    #[test]
    fn window_walk_reports_truncation_when_the_page_budget_is_exhausted() {
        let database = open_test_database();
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: WALKED_ADDRESS.to_string(),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let transaction = window_tx(
            "tx-page",
            Some(150_000),
            true,
            Some(WALKED_ADDRESS),
            Some(WALKED_ADDRESS),
        );
        let calls = Rc::new(RefCell::new(0usize));
        let calls_clone = Rc::clone(&calls);
        let outcome = block_on(sync_address_window_with(
            &database,
            WALKED_ADDRESS,
            100_000,
            200_000,
            1,
            move |_cursor| {
                *calls_clone.borrow_mut() += 1;
                let response = Ok(vec![transaction.clone()]);
                async move { response }
            },
        ))
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(*calls.borrow(), 1);
        assert_eq!(outcome.pages_used, 1);
        assert!(outcome.truncated);
        assert!(!outcome.rate_limited);
        assert_eq!(outcome.fetched, 1);
        assert_eq!(outcome.inserted, 1);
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
}
