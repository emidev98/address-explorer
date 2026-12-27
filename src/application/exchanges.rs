//! Exchange ledger service: CSV import, account/transaction workflows,
//! reconciliation, and manual on-chain linking.
use crate::application::addresses::listed_addresses_for_scope;
use crate::application::exchange_fiat::{ExchangeFiatService, FiatValue};
use crate::application::prices::PriceService;
use crate::application::transactions::{TransactionService, TransactionSyncError};
use crate::application::ProgressReporter;
use crate::clients::mempool::error::MempoolError;
use crate::data::repositories::{
    addresses as address_repository, catalogs as catalog_repository,
    exchanges as exchange_repository, settings as settings_repository,
};
use crate::data::{Database, DatabaseError};
use crate::domain::address::{validate_bitcoin_address, AddressScopeFilter};
use crate::domain::civil_time;
use crate::domain::csv::CsvError;
use crate::domain::exchange::{
    csv::{self, ParsedExchangeTx},
    matching::{self, MatchContext, OnChainClaims, OnChainLinkCandidate},
    ExchangeAccount, ExchangeAccountBulkTarget, ExchangeAccountDetail, ExchangeAccountList,
    ExchangeAccountTableQuery, ExchangeDuplicateChoice, ExchangeDuplicateInfo,
    ExchangeGapIndexFailure, ExchangeGapIndexSource, ExchangeGapIndexSummary, ExchangeKpiMetric,
    ExchangeKpiTransaction, ExchangeKpis, ExchangeLinkOutcome, ExchangeReconcileBatchSummary,
    ExchangeReconcileFailure, ExchangeTransaction, ExchangeTransactionBulkTarget,
    ExchangeTransactionDraft, ExchangeTransactionSaveOutcome, ExchangeTransactionSaveRequest,
    ExchangeTransactionTableQuery, ExchangeTxType, ImportDataMapping, ImportDataPreview,
    ImportDataPreviewRow, ImportDataSummary, MatchState, OnChainLink, OnChainLinkCandidateView,
    OnChainLinkScoringSettings, OnChainLinkSource,
};
use crate::domain::price::{fiat_to_sats, sats_to_fiat, USD_SYMBOL};
use crate::domain::table::{SortDirection, TablePage};
use std::collections::{BTreeMap, HashMap, HashSet};
const MAX_CSV_BYTES: usize = 25 * 1024 * 1024;
const MAX_CSV_ROWS: usize = 200_000;
const MAX_PAGE_SIZE: u32 = 500;
/// Provider addresses visited by one gap index run at most.
const MAX_LINK_GAP_PROVIDER_ADDRESSES: usize = 20;
/// Address-history pages one gap index click may request across all bands
/// and addresses.
const MAX_LINK_GAP_TOTAL_PAGES: usize = 100;
const SECONDS_PER_HOUR: i64 = 60 * 60;
/// Narrow-to-wide radii tried around the ledger timestamp before the full
/// candidate window.
const GAP_SEARCH_BAND_HOURS: &[i64] = &[6, 24, 7 * 24];
#[derive(Debug, thiserror::Error)]
pub enum ExchangeServiceError {
    #[error("{0}")]
    Validation(String),
    #[error("{0}")]
    Csv(#[from] CsvError),
    #[error("exchange account not found")]
    AccountNotFound,
    #[error("exchange transaction not found")]
    TransactionNotFound,
    #[error("database access failed: {0}")]
    Database(#[from] DatabaseError),
    #[error("transaction sync failed: {0}")]
    TransactionSync(#[from] TransactionSyncError),
}
pub struct ExchangeService {
    database: Database,
    fiat: ExchangeFiatService,
    progress: ProgressReporter,
}
impl ExchangeService {
    pub fn connect(database: Database) -> Self {
        Self {
            fiat: ExchangeFiatService::connect(database.clone()),
            database,
            progress: ProgressReporter::none(),
        }
    }
    pub(crate) fn with_progress(mut self, progress: ProgressReporter) -> Self {
        self.fiat = self.fiat.with_progress(progress.clone());
        self.progress = progress;
        self
    }
    pub async fn list_accounts(
        &self,
        query: &ExchangeAccountTableQuery,
    ) -> Result<ExchangeAccountList, ExchangeServiceError> {
        let sort = parse_account_sort(query.table.sort_by.as_deref(), query.table.sort_dir)?;
        let page_size = query.table.page_size.clamp(1, MAX_PAGE_SIZE);
        let offset = u64::from(query.table.page) * u64::from(page_size);
        let page = exchange_repository::list_accounts(&self.database, page_size, offset, sort)?;
        let mut transactions = exchange_repository::list_kpi_transactions(&self.database, None)?;
        let (kpis, conversion_warning) = self.kpis_for(&mut transactions).await?;
        Ok(ExchangeAccountList {
            page,
            kpis,
            conversion_warning,
        })
    }
    pub fn get_account(&self, id: i64) -> Result<ExchangeAccount, ExchangeServiceError> {
        exchange_repository::get_account(&self.database, id)?
            .ok_or(ExchangeServiceError::AccountNotFound)
    }
    pub async fn detail(&self, id: i64) -> Result<ExchangeAccountDetail, ExchangeServiceError> {
        let account = self.get_account(id)?;
        let mut transactions =
            exchange_repository::list_kpi_transactions(&self.database, Some(id))?;
        let (kpis, conversion_warning) = self.kpis_for(&mut transactions).await?;
        Ok(ExchangeAccountDetail {
            account,
            kpis,
            conversion_warning,
        })
    }
    /// Value the lean ledger projection in the current default currency. Both
    /// the exchanges list and the account detail use this path so their KPI
    /// cards always describe the same population the same way.
    async fn kpis_for(
        &self,
        transactions: &mut [ExchangeKpiTransaction],
    ) -> Result<(ExchangeKpis, Option<String>), ExchangeServiceError> {
        let target = self.fiat.target_currency()?;
        let mut warnings = Vec::new();
        if let Some(warning) = self
            .fiat
            .convert_kpi_transactions(&target, transactions)
            .await
        {
            warnings.push(warning);
        }
        let prices = PriceService::connect(self.database.clone());
        let (btc_prices, price_warning) =
            btc_prices(&prices, transactions, &target, &self.progress).await;
        if let Some(warning) = price_warning {
            warnings.push(warning);
        }
        let kpis = kpis(transactions, &target, &btc_prices);
        let conversion_warning = (!warnings.is_empty()).then(|| warnings.join(" "));
        Ok((kpis, conversion_warning))
    }
    pub async fn list_transactions(
        &self,
        query: &ExchangeTransactionTableQuery,
    ) -> Result<TablePage<ExchangeTransaction>, ExchangeServiceError> {
        self.get_account(query.exchange_id)?;
        let sort = parse_transaction_sort(query.table.sort_by.as_deref(), query.table.sort_dir)?;
        let page_size = query.table.page_size.clamp(1, MAX_PAGE_SIZE);
        let offset = u64::from(query.table.page) * u64::from(page_size);
        let mut page = exchange_repository::list_transactions(
            &self.database,
            &exchange_repository::TransactionPageQuery {
                exchange_id: query.exchange_id,
                limit: page_size,
                offset,
                sort,
            },
        )?;
        self.fiat.convert_transactions(&mut page.items).await;
        Ok(page)
    }
    pub fn create_account(
        &self,
        name: &str,
        provider_id: Option<i64>,
    ) -> Result<ExchangeAccount, ExchangeServiceError> {
        let name = validate_name(name)?;
        self.validate_provider(provider_id)?;
        Ok(exchange_repository::create_account(
            &self.database,
            &name,
            provider_id,
        )?)
    }
    pub fn update_account(
        &self,
        id: i64,
        name: &str,
        provider_id: Option<i64>,
    ) -> Result<ExchangeAccount, ExchangeServiceError> {
        let name = validate_name(name)?;
        self.validate_provider(provider_id)?;
        Ok(exchange_repository::update_account(
            &self.database,
            id,
            &name,
            provider_id,
        )?)
    }
    /// Delete several exchange accounts atomically; their ledger rows
    /// cascade and the affected provider balances are refreshed once.
    pub fn delete_accounts(
        &self,
        target: &ExchangeAccountBulkTarget,
    ) -> Result<usize, ExchangeServiceError> {
        match target {
            ExchangeAccountBulkTarget::Selection { ids } => {
                let ids = normalize_bulk_ids(ids, "exchange")?;
                Ok(exchange_repository::delete_accounts(&self.database, &ids)?)
            }
            ExchangeAccountBulkTarget::All => {
                Ok(exchange_repository::delete_listed_accounts(&self.database)?)
            }
        }
    }
    pub async fn preview_import_data(
        &self,
        csv_text: &str,
        mapping: Option<&ImportDataMapping>,
    ) -> Result<ImportDataPreview, ExchangeServiceError> {
        let document = parse_document(csv_text)?;
        let detected = csv::detect_parser(&document.headers, &document.rows);
        let (parsed, detected_id, detected_name) = parse_for_request(&document, detected, mapping)?;
        let skipped_non_btc = parsed
            .iter()
            .filter(|row| !csv::is_bitcoin_currency(&row.currency))
            .count();
        let btc_rows = parsed
            .into_iter()
            .filter(|row| csv::is_bitcoin_currency(&row.currency))
            .collect::<Vec<_>>();
        let target = self.fiat.target_currency()?;
        let preview_slice = btc_rows.iter().take(5).collect::<Vec<_>>();
        let values = preview_slice
            .iter()
            .filter_map(|row| {
                Some(FiatValue {
                    timestamp: row.timestamp,
                    amount: row.fiat_amount?,
                    currency: row.fiat_currency.clone().unwrap_or_default(),
                })
            })
            .collect::<Vec<_>>();
        let (converted, warning) = self.fiat.convert_values(&target, &values).await;
        let mut converted_iter = converted.into_iter();
        let preview = preview_slice
            .iter()
            .map(|row| {
                let converted = if row.fiat_amount.is_some() {
                    converted_iter.next().flatten()
                } else {
                    None
                };
                ImportDataPreviewRow {
                    timestamp: row.timestamp,
                    tx_type: row.tx_type,
                    amount_sats: row.amount.round() as i64,
                    currency: row.currency.clone(),
                    converted_fiat_amount: converted.or(row.fiat_amount),
                    converted_fiat_currency: if converted.is_some() {
                        Some(target.clone())
                    } else {
                        row.fiat_currency.clone()
                    },
                    tx_hash: row.tx_hash.clone(),
                }
            })
            .collect();
        Ok(ImportDataPreview {
            headers: document.headers,
            row_count: document.rows.len(),
            detected_parser_id: detected_id,
            detected_parser_name: detected_name,
            parsed_count: btc_rows.len(),
            skipped_non_btc,
            preview,
            converted_fiat_currency: target,
            conversion_warning: warning,
        })
    }
    pub async fn import_data(
        &self,
        exchange_id: Option<i64>,
        name: Option<&str>,
        provider_id: Option<i64>,
        csv_text: &str,
        mapping: Option<&ImportDataMapping>,
    ) -> Result<ImportDataSummary, ExchangeServiceError> {
        let document = parse_document(csv_text)?;
        let detected = csv::detect_parser(&document.headers, &document.rows);
        let (parsed, _, _) = parse_for_request(&document, detected, mapping)?;
        let skipped_non_btc = parsed
            .iter()
            .filter(|row| !csv::is_bitcoin_currency(&row.currency))
            .count();
        let btc_rows = parsed
            .into_iter()
            .filter(|row| csv::is_bitcoin_currency(&row.currency))
            .collect::<Vec<_>>();
        let created = exchange_id.is_none();
        let account = if let Some(id) = exchange_id {
            self.get_account(id)?
        } else {
            let name = name.ok_or_else(|| {
                ExchangeServiceError::Validation("Enter an exchange name.".to_string())
            })?;
            self.create_account(name, provider_id)?
        };
        if btc_rows.is_empty() {
            return Ok(ImportDataSummary {
                exchange_id: account.id,
                created,
                inserted: 0,
                duplicates: 0,
                auto_linked: 0,
                skipped_non_btc,
                conversion_warning: None,
            });
        }
        let row_total = btc_rows.len() as u64;
        self.progress.determinate(0, row_total);
        let exchange_repository::ExistingIdentities {
            fingerprints: mut existing_fingerprints,
            linked_txids,
            shareable_txids,
        } = exchange_repository::existing_identities(&self.database, account.id)?;
        let scoring = settings_repository::load_on_chain_link_scoring(&self.database)?;
        let scoring = scoring.normalized();
        let mut claims = OnChainClaims::from_linked_txids(&linked_txids);
        for txid in &shareable_txids {
            claims.claim(txid.clone(), true);
        }
        let mut writes = Vec::new();
        let mut duplicates = 0;
        let mut auto_linked = 0;
        let mut batch_counterparties: HashMap<(String, String), u32> = HashMap::new();
        let now = civil_time::now_epoch_seconds();
        for (index, mut parsed) in btc_rows.into_iter().enumerate() {
            if existing_fingerprints.contains(&parsed.fingerprint) {
                duplicates += 1;
                self.progress.determinate((index + 1) as u64, row_total);
                continue;
            }
            if status_is_failed(&parsed.raw_data) || !network_is_onchain(&parsed.raw_data) {
                self.progress.determinate((index + 1) as u64, row_total);
                continue;
            }
            if parsed.tx_hash.is_none() {
                parsed.tx_hash = extract_txid(&parsed.raw_data, parsed.description.as_deref());
            }
            existing_fingerprints.insert(parsed.fingerprint.clone());
            let mut write = write_from_parsed(&parsed);
            let temporary = ExchangeTransaction {
                id: 0,
                exchange_id: account.id,
                fingerprint: parsed.fingerprint.clone(),
                timestamp: parsed.timestamp,
                tx_type: parsed.tx_type,
                amount_sats: write.amount_sats,
                currency: parsed.currency.clone(),
                fiat_amount: parsed.fiat_amount,
                fiat_currency: parsed.fiat_currency.clone(),
                converted_fiat_amount: None,
                converted_fiat_currency: None,
                converted_fee_amount: None,
                converted_fee_currency: None,
                fee: parsed.fee,
                fee_currency: parsed.fee_currency.clone(),
                tx_hash: parsed.tx_hash.clone(),
                description: parsed.description.clone(),
                raw_data: parsed.raw_data.clone(),
                match_state: MatchState::Unmatched,
                matched_tx_id: None,
                on_chain_link: None,
                is_manually_edited: false,
                is_intentional_duplicate: false,
            };
            let counterparty = extract_counterparty(
                parsed.tx_type,
                &parsed.raw_data,
                parsed.description.as_deref(),
            )
            .and_then(|address| validate_bitcoin_address(&address).ok());
            let counterparty_seen = match counterparty.as_deref() {
                Some(address) => {
                    let prior = exchange_repository::counterparty_seen(
                        &self.database,
                        account.id,
                        parsed.tx_type,
                        address,
                    )?;
                    let key = (parsed.tx_type.as_str().to_string(), address.to_string());
                    let seen_in_batch = batch_counterparties.entry(key).or_insert(0);
                    let seen = prior.saturating_add(*seen_in_batch).saturating_add(1);
                    *seen_in_batch = seen_in_batch.saturating_add(1);
                    seen
                }
                None => 0,
            };
            let (from_time, to_time) = matching::candidate_window(parsed.timestamp, &scoring);
            let on_chain = exchange_repository::load_match_candidates(
                &self.database,
                &exchange_repository::MatchLoadScope {
                    provider_id: account.provider_id,
                    from_time,
                    to_time,
                },
                exchange_repository::MATCH_CANDIDATE_CAP,
            )?;
            let result = matching::match_transaction(
                &temporary,
                &on_chain,
                &MatchContext {
                    scoring: &scoring,
                    claims: &claims,
                    provider_id: account.provider_id,
                    counterparty: counterparty.as_deref(),
                    counterparty_seen,
                    price_deviation: None,
                    linked_at: now,
                },
            );
            let state = result.match_state;
            if let Some(link) = result.on_chain_link {
                write.match_state = state;
                write.matched_tx_id = Some(link.txid.clone());
                claims.claim(link.txid.clone(), temporary.is_intentional_duplicate);
                write.on_chain_link = Some(link);
                auto_linked += 1;
            }
            writes.push(write);
            self.progress.determinate((index + 1) as u64, row_total);
        }
        exchange_repository::insert_imported_transactions(
            &self.database,
            account.id,
            &writes,
            now,
        )?;
        self.progress.determinate(row_total, row_total);
        let inserted = writes.len();
        Ok(ImportDataSummary {
            exchange_id: account.id,
            created,
            inserted,
            duplicates,
            auto_linked,
            skipped_non_btc,
            conversion_warning: None,
        })
    }
    pub async fn save_transaction(
        &self,
        request: &ExchangeTransactionSaveRequest,
    ) -> Result<ExchangeTransactionSaveOutcome, ExchangeServiceError> {
        self.get_account(request.exchange_id)?;
        let draft = &request.draft;
        if draft.timestamp <= 0 {
            return Err(ExchangeServiceError::Validation(
                "Enter a valid transaction date and time.".to_string(),
            ));
        }
        let currency = draft.currency.trim().to_ascii_uppercase();
        if !csv::is_bitcoin_currency(&currency) {
            return Err(ExchangeServiceError::Validation(
                "Only BTC/XBT exchange transactions are supported.".to_string(),
            ));
        }
        let tx_hash = draft
            .tx_hash
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let fingerprint = exchange_repository::fingerprint_for(
            draft.timestamp,
            draft.amount_sats,
            &currency,
            draft.tx_type,
            tx_hash.as_deref(),
        );
        let existing = request
            .transaction_id
            .map(|id| {
                exchange_repository::get_transaction(&self.database, id)?
                    .ok_or(ExchangeServiceError::TransactionNotFound)
            })
            .transpose()?;
        let duplicate = exchange_repository::find_by_fingerprint(
            &self.database,
            request.exchange_id,
            &fingerprint,
            request.transaction_id,
        )?;
        if let (Some(duplicate), None) = (&duplicate, request.duplicate_choice) {
            return Ok(ExchangeTransactionSaveOutcome::Duplicate(duplicate_info(
                duplicate,
            )));
        }
        let replace_id = match request.duplicate_choice {
            Some(ExchangeDuplicateChoice::Replace) => duplicate.as_ref().map(|row| row.id),
            _ => None,
        };
        let mut write = ExchangeTransactionWriteBuilder::new(
            fingerprint,
            draft.timestamp,
            draft.tx_type,
            draft.amount_sats,
            currency,
            draft.fiat_amount,
            draft.fiat_currency.clone(),
            csv::normalize_fee(draft.fee, draft.fee_currency.as_deref()),
            draft.fee_currency.clone(),
            tx_hash,
            draft.description.clone(),
            existing
                .as_ref()
                .map(|row| row.raw_data.clone())
                .unwrap_or_else(|| manual_raw_data(draft)),
        )
        .build();
        write.is_manually_edited = true;
        write.is_intentional_duplicate = match request.duplicate_choice {
            Some(ExchangeDuplicateChoice::Replace) => false,
            Some(ExchangeDuplicateChoice::KeepBoth) => true,
            None => existing
                .as_ref()
                .is_some_and(|row| row.is_intentional_duplicate),
        };
        if let Some(existing) = &existing {
            let match_relevant_changed = existing.timestamp != write.timestamp
                || existing.amount_sats != write.amount_sats
                || existing.currency != write.currency
                || existing.tx_type != write.tx_type
                || existing.tx_hash != write.tx_hash;
            if existing.match_state == MatchState::ManualMatch {
                write.match_state = MatchState::ManualMatch;
                write.matched_tx_id = existing.matched_tx_id.clone();
                write.on_chain_link = existing.on_chain_link.clone();
            } else if !match_relevant_changed {
                write.match_state = existing.match_state;
                write.matched_tx_id = existing.matched_tx_id.clone();
                write.on_chain_link = existing.on_chain_link.clone();
            }
        }
        let saved = exchange_repository::save_transaction(
            &self.database,
            request.exchange_id,
            request.transaction_id,
            replace_id,
            &write,
        )?;
        let mut saved = saved;
        self.fiat
            .convert_transactions(std::slice::from_mut(&mut saved))
            .await;
        Ok(ExchangeTransactionSaveOutcome::Saved(Box::new(saved)))
    }
    /// Delete ledger transactions of one account atomically.
    pub fn delete_transactions(
        &self,
        exchange_id: i64,
        target: &ExchangeTransactionBulkTarget,
    ) -> Result<usize, ExchangeServiceError> {
        match target {
            ExchangeTransactionBulkTarget::Selection { ids } => {
                let ids = normalize_bulk_ids(ids, "transaction")?;
                Ok(exchange_repository::delete_transactions(
                    &self.database,
                    exchange_id,
                    &ids,
                )?)
            }
            ExchangeTransactionBulkTarget::All => Ok(
                exchange_repository::delete_transactions_for_account(&self.database, exchange_id)?,
            ),
        }
    }
    pub async fn get_transaction(
        &self,
        exchange_id: i64,
        transaction_id: i64,
    ) -> Result<ExchangeTransaction, ExchangeServiceError> {
        let mut transaction = exchange_repository::get_transaction(&self.database, transaction_id)?
            .ok_or(ExchangeServiceError::TransactionNotFound)?;
        if transaction.exchange_id != exchange_id {
            return Err(ExchangeServiceError::TransactionNotFound);
        }
        self.fiat
            .convert_transactions(std::slice::from_mut(&mut transaction))
            .await;
        Ok(transaction)
    }
    pub async fn reconcile(&self, exchange_id: i64) -> Result<(), ExchangeServiceError> {
        let account = self.get_account(exchange_id)?;
        let scoring = settings_repository::load_on_chain_link_scoring(&self.database)?;
        self.reconcile_account(exchange_id, account.provider_id, &scoring.normalized())
    }
    /// Reconcile several exchange accounts in one request.
    ///
    /// The on-chain transaction cache and scoring settings are loaded once.
    /// Each account is matched and updated independently: a failure is
    /// reported for that account and the remaining accounts still run.
    pub fn reconcile_many(
        &self,
        target: &ExchangeAccountBulkTarget,
    ) -> Result<ExchangeReconcileBatchSummary, ExchangeServiceError> {
        let ids = match target {
            ExchangeAccountBulkTarget::Selection { ids } => normalize_bulk_ids(ids, "exchange")?,
            ExchangeAccountBulkTarget::All => {
                exchange_repository::list_listed_account_ids(&self.database)?
            }
        };
        let scoring = settings_repository::load_on_chain_link_scoring(&self.database)?;
        let scoring = scoring.normalized();
        let total = ids.len() as u64;
        if total > 0 {
            self.progress.determinate(0, total);
        }
        let no_progress = ProgressReporter::none();
        let mut completed = 0u64;
        let mut summary = ExchangeReconcileBatchSummary::default();
        for exchange_id in ids {
            let account = match self.get_account(exchange_id) {
                Ok(account) => account,
                Err(ExchangeServiceError::AccountNotFound) => {
                    summary.failed.push(ExchangeReconcileFailure {
                        exchange_id,
                        name: None,
                        error: "exchange account not found".to_string(),
                    });
                    completed += 1;
                    self.progress.determinate(completed, total);
                    continue;
                }
                Err(error) => return Err(error),
            };
            let name = account.name;
            match self.reconcile_account_with_progress(
                exchange_id,
                account.provider_id,
                &scoring,
                &no_progress,
            ) {
                Ok(()) => summary.reconciled += 1,
                Err(error) => summary.failed.push(ExchangeReconcileFailure {
                    exchange_id,
                    name: Some(name),
                    error: error.to_string(),
                }),
            }
            completed += 1;
            self.progress.determinate(completed, total);
        }
        if total > 0 {
            self.progress.determinate(total, total);
        }
        Ok(summary)
    }
    fn reconcile_account(
        &self,
        exchange_id: i64,
        provider_id: Option<i64>,
        scoring: &OnChainLinkScoringSettings,
    ) -> Result<(), ExchangeServiceError> {
        self.reconcile_account_with_progress(exchange_id, provider_id, scoring, &self.progress)
    }
    fn reconcile_account_with_progress(
        &self,
        exchange_id: i64,
        provider_id: Option<i64>,
        scoring: &OnChainLinkScoringSettings,
        progress: &ProgressReporter,
    ) -> Result<(), ExchangeServiceError> {
        progress.indeterminate();
        let transactions =
            exchange_repository::list_account_transactions(&self.database, exchange_id)?;
        let (from_time, to_time) = match (
            transactions.iter().map(|row| row.timestamp).min(),
            transactions.iter().map(|row| row.timestamp).max(),
        ) {
            (Some(first), Some(last)) => (
                matching::candidate_window(first, scoring).0,
                matching::candidate_window(last, scoring).1,
            ),
            _ => (0, 0),
        };
        let on_chain = exchange_repository::load_match_candidates(
            &self.database,
            &exchange_repository::MatchLoadScope {
                provider_id,
                from_time,
                to_time,
            },
            exchange_repository::MATCH_CANDIDATE_CAP,
        )?;
        let mut claims = OnChainClaims::new();
        for transaction in &transactions {
            if transaction.match_state == MatchState::ManualMatch {
                if let Some(txid) = transaction_link_txid(transaction) {
                    claims.claim(txid, transaction.is_intentional_duplicate);
                }
            }
        }
        let total = transactions.len() as u64;
        if total > 0 {
            progress.determinate(0, total);
        }
        let now = civil_time::now_epoch_seconds();
        let mut updates = Vec::new();
        for (index, transaction) in transactions.into_iter().enumerate() {
            if transaction.match_state == MatchState::ManualMatch {
                progress.determinate((index + 1) as u64, total);
                continue;
            }
            let context = exchange_repository::load_match_context(&self.database, transaction.id)?;
            let counterparty = context
                .counterparty
                .as_deref()
                .and_then(|address| validate_bitcoin_address(address).ok());
            let mut result = matching::match_transaction(
                &transaction,
                &on_chain,
                &MatchContext {
                    scoring,
                    claims: &claims,
                    provider_id: provider_id.or(context.provider_id),
                    counterparty: counterparty.as_deref(),
                    counterparty_seen: context.counterparty_seen,
                    price_deviation: context.price_deviation,
                    linked_at: now,
                },
            );
            if let (Some(existing), Some(next)) =
                (&transaction.on_chain_link, result.on_chain_link.as_mut())
            {
                if existing.txid == next.txid && existing.source == next.source {
                    next.linked_at = existing.linked_at;
                }
            }
            if let Some(link) = &result.on_chain_link {
                claims.claim(link.txid.clone(), transaction.is_intentional_duplicate);
            }
            if result.match_state != transaction.match_state
                || result.matched_tx_id != transaction.matched_tx_id
                || result.on_chain_link != transaction.on_chain_link
            {
                updates.push((
                    transaction.id,
                    result.match_state,
                    result.matched_tx_id,
                    result.on_chain_link,
                ));
            }
            progress.determinate((index + 1) as u64, total);
        }
        exchange_repository::update_match_states(&self.database, exchange_id, &updates)?;
        if total > 0 {
            progress.determinate(total, total);
        }
        Ok(())
    }
    pub fn candidates(
        &self,
        transaction_id: i64,
        search: &str,
    ) -> Result<Vec<OnChainLinkCandidateView>, ExchangeServiceError> {
        let transaction = exchange_repository::get_transaction(&self.database, transaction_id)?
            .ok_or(ExchangeServiceError::TransactionNotFound)?;
        let identities =
            exchange_repository::existing_identities(&self.database, transaction.exchange_id)?;
        let mut linked = identities.linked_txids;
        if let Some(txid) = transaction_link_txid(&transaction) {
            linked.remove(&txid);
        }
        let scoring = settings_repository::load_on_chain_link_scoring(&self.database)?;
        let scoring = scoring.normalized();
        let account = self.get_account(transaction.exchange_id)?;
        let context = exchange_repository::load_match_context(&self.database, transaction.id)?;
        let counterparty = context
            .counterparty
            .as_deref()
            .and_then(|address| validate_bitcoin_address(address).ok());
        let (from_time, to_time) = matching::candidate_window(transaction.timestamp, &scoring);
        let mut on_chain = exchange_repository::load_match_candidates(
            &self.database,
            &exchange_repository::MatchLoadScope {
                provider_id: account.provider_id,
                from_time,
                to_time,
            },
            exchange_repository::MATCH_CANDIDATE_CAP,
        )?;
        let exact = matching::exact_txid(&transaction).or_else(|| {
            transaction_link_txid(&transaction).and_then(|txid| matching::normalize_txid(&txid))
        });
        if let Some(txid) = exact {
            if !on_chain
                .iter()
                .any(|candidate| candidate.txid.eq_ignore_ascii_case(&txid))
            {
                if let Some(candidate) =
                    exchange_repository::load_on_chain_transaction(&self.database, &txid)?
                {
                    on_chain.push(candidate);
                }
            }
        }
        Ok(matching::candidates(
            &transaction,
            &on_chain,
            search,
            &MatchContext {
                scoring: &scoring,
                claims: &OnChainClaims::new(),
                provider_id: account.provider_id,
                counterparty: counterparty.as_deref(),
                counterparty_seen: context.counterparty_seen,
                price_deviation: context.price_deviation,
                linked_at: civil_time::now_epoch_seconds(),
            },
            &linked,
        )
        .into_iter()
        .map(|candidate| candidate_view(&self.database, candidate))
        .collect())
    }
    /// Index the blocks around one ledger row without linking it.
    ///
    /// A valid cached or uncached txid supplies its real block height first.
    /// Otherwise the nearest best-chain block to the ledger timestamp is the
    /// centre, with ties to the lower height. The row's validated counterparty,
    /// or up to twenty stored provider addresses, are then walked over the
    /// block before, the centre, and the block after. Only confirmed rows
    /// inside that height window are persisted.
    pub async fn index_link_gap(
        &self,
        transaction_id: i64,
    ) -> Result<ExchangeGapIndexSummary, ExchangeServiceError> {
        let transaction = exchange_repository::get_transaction(&self.database, transaction_id)?
            .ok_or(ExchangeServiceError::TransactionNotFound)?;
        if !matching::is_on_chain_linkable(transaction.tx_type) {
            return Err(ExchangeServiceError::Validation(
                "Only withdrawals and deposits can index an on-chain window.".to_string(),
            ));
        }
        self.progress.indeterminate();
        let transactions = TransactionService::connect(self.database.clone());
        let mut summary = ExchangeGapIndexSummary {
            source: ExchangeGapIndexSource::Window,
            addresses: 0,
            fetched: 0,
            inserted: 0,
            rate_limited: false,
            truncated: false,
            failures: Vec::new(),
        };
        if let Some(txid) = matching::exact_txid(&transaction).or_else(|| {
            transaction_link_txid(&transaction).and_then(|txid| matching::normalize_txid(&txid))
        }) {
            if exchange_repository::load_on_chain_transaction(&self.database, &txid)?.is_some() {
                summary.source = ExchangeGapIndexSource::Exact;
                summary.addresses = 1;
                summary.fetched = 1;
                return Ok(summary);
            }
            match transactions.sync_exact_transaction(&txid).await {
                Ok(result) => {
                    summary.source = ExchangeGapIndexSource::Exact;
                    summary.addresses = 1;
                    summary.fetched = result.fetched;
                    summary.inserted = result.inserted;
                    summary.rate_limited = result.rate_limited;
                    summary.truncated = result.truncated;
                    return Ok(summary);
                }
                Err(TransactionSyncError::Mempool(MempoolError::RateLimited)) => {
                    summary.rate_limited = true;
                    return Ok(summary);
                }
                Err(_) => {}
            }
        }
        let scoring = settings_repository::load_on_chain_link_scoring(&self.database)?.normalized();
        let bands = gap_search_bands(transaction.timestamp, &scoring);
        let addresses = self.link_gap_addresses(&transaction)?;
        let total_steps = (bands.len() * addresses.len()) as u64;
        self.progress.determinate(0, total_steps);
        let mut pages_remaining = MAX_LINK_GAP_TOTAL_PAGES;
        let mut failed = HashSet::new();
        let mut visited = HashSet::new();
        let mut completed_steps = 0u64;
        let mut stopped = false;
        for band in &bands {
            for address in &addresses {
                if stopped || pages_remaining == 0 {
                    stopped = true;
                    break;
                }
                if failed.contains(address) {
                    continue;
                }
                visited.insert(address.clone());
                match transactions
                    .sync_address_window(address, band.0, band.1, pages_remaining)
                    .await
                {
                    Ok(result) => {
                        summary.fetched += result.fetched;
                        summary.inserted += result.inserted;
                        summary.rate_limited |= result.rate_limited;
                        summary.truncated |= result.truncated;
                        pages_remaining = pages_remaining.saturating_sub(result.pages_used);
                        if result.rate_limited {
                            stopped = true;
                        }
                    }
                    Err(error) => {
                        failed.insert(address.clone());
                        summary.failures.push(ExchangeGapIndexFailure {
                            address: address.clone(),
                            error: error.to_string(),
                        });
                    }
                }
                completed_steps += 1;
                self.progress
                    .determinate(completed_steps.min(total_steps), total_steps);
            }
            if stopped || pages_remaining == 0 {
                break;
            }
            let strong_candidate =
                self.candidates(transaction_id, "")?
                    .into_iter()
                    .any(|candidate| {
                        candidate.source == OnChainLinkSource::Hash
                            || candidate.likeliness >= scoring.min_match_score
                    });
            if strong_candidate {
                break;
            }
        }
        if pages_remaining == 0 && completed_steps < total_steps && !summary.rate_limited {
            summary.truncated = true;
        }
        summary.addresses = visited.len();
        Ok(summary)
    }
    /// Addresses a gap walk may visit: the validated counterparty first, then
    /// the provider's stored addresses capped at twenty, then stored wallets.
    fn link_gap_addresses(
        &self,
        transaction: &ExchangeTransaction,
    ) -> Result<Vec<String>, ExchangeServiceError> {
        let context = exchange_repository::load_match_context(&self.database, transaction.id)?;
        let mut addresses = Vec::new();
        if let Some(counterparty) = context
            .counterparty
            .as_deref()
            .and_then(|address| validate_bitcoin_address(address).ok())
        {
            push_unique_address(&mut addresses, counterparty);
        }
        if let Some(provider_id) = context.provider_id {
            for address in exchange_repository::list_provider_addresses(
                &self.database,
                provider_id,
                MAX_LINK_GAP_PROVIDER_ADDRESSES,
            )? {
                push_unique_address(&mut addresses, address);
            }
        }
        for address in listed_addresses_for_scope(&self.database, AddressScopeFilter::Wallets)? {
            push_unique_address(&mut addresses, address);
        }
        if addresses.is_empty() {
            return Err(ExchangeServiceError::Validation(
                "This row has no counterparty address, stored provider address, or wallet address to index."
                    .to_string(),
            ));
        }
        Ok(addresses)
    }
    pub fn link(
        &self,
        transaction_id: i64,
        txid: &str,
        allow_duplicate: bool,
    ) -> Result<ExchangeLinkOutcome, ExchangeServiceError> {
        let transaction = exchange_repository::get_transaction(&self.database, transaction_id)?
            .ok_or(ExchangeServiceError::TransactionNotFound)?;
        if !matching::is_on_chain_linkable(transaction.tx_type) {
            return Err(ExchangeServiceError::Validation(
                "Only deposits and withdrawals can be linked.".to_string(),
            ));
        }
        let txid = matching::normalize_txid(txid).ok_or_else(|| {
            ExchangeServiceError::Validation(
                "Enter a valid 64-character hexadecimal transaction id.".to_string(),
            )
        })?;
        let candidate = exchange_repository::load_on_chain_transaction(&self.database, &txid)?
            .ok_or_else(|| {
                ExchangeServiceError::Validation("On-chain transaction not found.".into())
            })?;
        let duplicate = exchange_repository::list_account_transactions(
            &self.database,
            transaction.exchange_id,
        )?
        .into_iter()
        .find(|row| {
            row.id != transaction.id
                && row
                    .on_chain_link
                    .as_ref()
                    .map(|link| link.txid.as_str())
                    .or(row.matched_tx_id.as_deref())
                    .is_some_and(|stored| stored.trim().eq_ignore_ascii_case(&txid))
        });
        if let (Some(duplicate), false) = (&duplicate, allow_duplicate) {
            return Ok(ExchangeLinkOutcome::Duplicate(duplicate_info(duplicate)));
        }
        let link = OnChainLink {
            txid: txid.clone(),
            local_addresses: candidate.local_addresses.clone(),
            source: OnChainLinkSource::Manual,
            linked_at: civil_time::now_epoch_seconds(),
        };
        let updated = exchange_repository::set_link(
            &self.database,
            transaction.exchange_id,
            transaction.id,
            MatchState::ManualMatch,
            Some(txid.as_str()),
            Some(&link),
            allow_duplicate,
        )?;
        Ok(ExchangeLinkOutcome::Linked(Box::new(updated)))
    }
    pub fn clear_link(
        &self,
        transaction_id: i64,
    ) -> Result<ExchangeTransaction, ExchangeServiceError> {
        let transaction = exchange_repository::get_transaction(&self.database, transaction_id)?
            .ok_or(ExchangeServiceError::TransactionNotFound)?;
        Ok(exchange_repository::set_link(
            &self.database,
            transaction.exchange_id,
            transaction.id,
            MatchState::Unmatched,
            None,
            None,
            false,
        )?)
    }
    fn validate_provider(&self, provider_id: Option<i64>) -> Result<(), ExchangeServiceError> {
        if let Some(provider_id) = provider_id {
            if !catalog_repository::exchange_provider_exists(&self.database, provider_id)? {
                return Err(ExchangeServiceError::Validation(
                    "Choose an existing exchange provider.".to_string(),
                ));
            }
        }
        Ok(())
    }
}
fn validate_name(name: &str) -> Result<String, ExchangeServiceError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(ExchangeServiceError::Validation(
            "Enter an exchange name.".to_string(),
        ));
    }
    if name.chars().count() > 200 {
        return Err(ExchangeServiceError::Validation(
            "The exchange name is limited to 200 characters.".to_string(),
        ));
    }
    Ok(name.to_string())
}
/// Time bands around the ledger timestamp, narrowed to the candidate window
/// and ordered from narrowest to widest.
fn gap_search_bands(timestamp: i64, scoring: &OnChainLinkScoringSettings) -> Vec<(i64, i64)> {
    let (window_from, window_to) = matching::candidate_window(timestamp, scoring);
    let mut bands = Vec::new();
    for hours in GAP_SEARCH_BAND_HOURS {
        let radius = hours.saturating_mul(SECONDS_PER_HOUR);
        let from = timestamp.saturating_sub(radius).max(window_from);
        let to = timestamp.saturating_add(radius).min(window_to);
        if from <= to && !bands.contains(&(from, to)) {
            bands.push((from, to));
        }
    }
    if window_from <= window_to && !bands.contains(&(window_from, window_to)) {
        bands.push((window_from, window_to));
    }
    bands
}
fn push_unique_address(addresses: &mut Vec<String>, address: String) {
    if !addresses.contains(&address) {
        addresses.push(address);
    }
}
/// Deduplicate and validate a batch selection before it reaches the
/// repository. Sorting also gives the SQL parameters a deterministic order.
fn normalize_bulk_ids(ids: &[i64], noun: &str) -> Result<Vec<i64>, ExchangeServiceError> {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Err(ExchangeServiceError::Validation(format!(
            "Select at least one {noun}."
        )));
    }
    Ok(ids)
}
fn parse_account_sort(
    key: Option<&str>,
    direction: SortDirection,
) -> Result<
    Option<(
        exchange_repository::ExchangeAccountSortColumn,
        SortDirection,
    )>,
    ExchangeServiceError,
> {
    match key {
        None => Ok(None),
        Some(key) => exchange_repository::ExchangeAccountSortColumn::from_key(key)
            .map(|column| Some((column, direction)))
            .ok_or_else(|| ExchangeServiceError::Validation(format!("unknown sort column: {key}"))),
    }
}
fn parse_transaction_sort(
    key: Option<&str>,
    direction: SortDirection,
) -> Result<
    Option<(
        exchange_repository::ExchangeTransactionSortColumn,
        SortDirection,
    )>,
    ExchangeServiceError,
> {
    match key {
        None => Ok(None),
        Some(key) => exchange_repository::ExchangeTransactionSortColumn::from_key(key)
            .map(|column| Some((column, direction)))
            .ok_or_else(|| ExchangeServiceError::Validation(format!("unknown sort column: {key}"))),
    }
}
fn parse_document(text: &str) -> Result<csv::CsvDocument, ExchangeServiceError> {
    if text.len() > MAX_CSV_BYTES {
        return Err(ExchangeServiceError::Validation(
            "The CSV file is too large.".to_string(),
        ));
    }
    let document = csv::parse_csv_text(text)?;
    if document.rows.len() > MAX_CSV_ROWS {
        return Err(ExchangeServiceError::Validation(
            "The CSV file contains too many rows.".to_string(),
        ));
    }
    Ok(document)
}
type ParsedCsv = (Vec<ParsedExchangeTx>, Option<String>, Option<String>);
fn parse_for_request(
    document: &csv::CsvDocument,
    detected: Option<csv::ParserKind>,
    mapping: Option<&ImportDataMapping>,
) -> Result<ParsedCsv, ExchangeServiceError> {
    if let Some(mapping) = mapping.filter(|mapping| mapping.is_complete()) {
        return Ok((csv::parse_manual_rows(&document.rows, mapping), None, None));
    }
    if let Some(kind) = detected {
        let info = kind.info();
        return Ok((
            csv::parse_rows(kind, &document.rows),
            Some(info.id.to_string()),
            Some(info.name.to_string()),
        ));
    }
    Ok((Vec::new(), None, None))
}
fn raw_field<'a>(raw_data: &'a BTreeMap<String, String>, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| raw_data.get(*key))
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}
fn status_is_failed(raw_data: &BTreeMap<String, String>) -> bool {
    raw_field(raw_data, &["Status", "State", "status"])
        .map(str::to_ascii_lowercase)
        .is_some_and(|status| {
            ["fail", "cancel", "revert"]
                .iter()
                .any(|word| status.contains(word))
        })
}
fn network_is_onchain(raw_data: &BTreeMap<String, String>) -> bool {
    raw_field(raw_data, &["Network", "network"]).is_none_or(|network| {
        matches!(
            network.to_ascii_lowercase().as_str(),
            "btc" | "bitcoin" | "on-chain" | "onchain"
        )
    })
}
fn extract_txid(raw_data: &BTreeMap<String, String>, description: Option<&str>) -> Option<String> {
    raw_data
        .values()
        .map(String::as_str)
        .chain(description)
        .flat_map(|value| value.split(|character: char| !character.is_ascii_hexdigit()))
        .find(|token| token.len() == 64)
        .map(str::to_string)
}
fn first_valid_address(value: &str) -> Option<String> {
    value
        .split(|character: char| !character.is_ascii_alphanumeric())
        .find(|token| validate_bitcoin_address(token).is_ok())
        .map(str::to_string)
}
fn extract_counterparty(
    tx_type: ExchangeTxType,
    raw_data: &BTreeMap<String, String>,
    description: Option<&str>,
) -> Option<String> {
    let keys: &[&str] = match tx_type {
        ExchangeTxType::Withdrawal => &["Address", "address", "Destination Address", "To Address"],
        ExchangeTxType::Deposit => &["Source Address", "From Address", "Address", "address"],
        _ => return None,
    };
    raw_field(raw_data, keys)
        .and_then(first_valid_address)
        .or_else(|| description.and_then(first_valid_address))
}
fn write_from_parsed(parsed: &ParsedExchangeTx) -> exchange_repository::ExchangeTransactionWrite {
    ExchangeTransactionWriteBuilder::new(
        parsed.fingerprint.clone(),
        parsed.timestamp,
        parsed.tx_type,
        parsed.amount.round() as i64,
        parsed.currency.clone(),
        parsed.fiat_amount,
        parsed.fiat_currency.clone(),
        csv::normalize_fee(parsed.fee, parsed.fee_currency.as_deref()),
        parsed.fee_currency.clone(),
        parsed.tx_hash.clone(),
        parsed.description.clone(),
        parsed.raw_data.clone(),
    )
    .build()
}
struct ExchangeTransactionWriteBuilder {
    write: exchange_repository::ExchangeTransactionWrite,
}
impl ExchangeTransactionWriteBuilder {
    #[allow(clippy::too_many_arguments)]
    fn new(
        fingerprint: String,
        timestamp: i64,
        tx_type: ExchangeTxType,
        amount_sats: i64,
        currency: String,
        fiat_amount: Option<f64>,
        fiat_currency: Option<String>,
        fee: Option<f64>,
        fee_currency: Option<String>,
        tx_hash: Option<String>,
        description: Option<String>,
        raw_data: BTreeMap<String, String>,
    ) -> Self {
        Self {
            write: exchange_repository::ExchangeTransactionWrite {
                fingerprint,
                timestamp,
                tx_type,
                amount_sats,
                currency,
                fiat_amount,
                fiat_currency,
                fee,
                fee_currency,
                tx_hash,
                description,
                raw_data,
                match_state: MatchState::Unmatched,
                matched_tx_id: None,
                on_chain_link: None,
                is_manually_edited: false,
                is_intentional_duplicate: false,
            },
        }
    }
    fn build(self) -> exchange_repository::ExchangeTransactionWrite {
        self.write
    }
}
fn manual_raw_data(draft: &ExchangeTransactionDraft) -> BTreeMap<String, String> {
    let mut raw = BTreeMap::new();
    raw.insert("source".into(), "manual-entry".into());
    raw.insert(
        "createdAt".into(),
        civil_time::format_datetime(civil_time::now_epoch_seconds()),
    );
    raw.insert("timestamp".into(), draft.timestamp.to_string());
    raw.insert("type".into(), draft.tx_type.as_str().into());
    raw.insert("amount".into(), draft.amount_sats.to_string());
    raw.insert("currency".into(), draft.currency.clone());
    if let Some(value) = draft.fiat_amount {
        raw.insert("fiatAmount".into(), value.to_string());
    }
    if let Some(value) = &draft.fiat_currency {
        raw.insert("fiatCurrency".into(), value.clone());
    }
    if let Some(value) = draft.fee {
        raw.insert("fee".into(), value.to_string());
    }
    if let Some(value) = &draft.fee_currency {
        raw.insert("feeCurrency".into(), value.clone());
    }
    if let Some(value) = &draft.tx_hash {
        raw.insert("txHash".into(), value.clone());
    }
    if let Some(value) = &draft.description {
        raw.insert("description".into(), value.clone());
    }
    raw
}
fn duplicate_info(transaction: &ExchangeTransaction) -> ExchangeDuplicateInfo {
    ExchangeDuplicateInfo {
        transaction_id: transaction.id,
        tx_type: transaction.tx_type,
        amount_sats: transaction.amount_sats,
        currency: transaction.currency.clone(),
        timestamp: transaction.timestamp,
        tx_hash: transaction.tx_hash.clone(),
        description: transaction.description.clone(),
    }
}
fn candidate_view(
    database: &Database,
    candidate: OnChainLinkCandidate,
) -> OnChainLinkCandidateView {
    let local_addresses = candidate
        .local_addresses
        .into_iter()
        .map(|address| {
            let label = address_repository::get_address(database, &address)
                .ok()
                .flatten()
                .and_then(|row| row.description);
            crate::domain::exchange::ExchangeCandidateAddress { address, label }
        })
        .collect();
    OnChainLinkCandidateView {
        txid: candidate.txid,
        local_addresses,
        source: candidate.source,
        likeliness: candidate.likeliness,
        amount_delta_sats: candidate.amount_delta_sats,
        timestamp_delta_seconds: candidate.timestamp_delta_seconds,
        known_movement_sats: candidate.known_movement_sats,
        fee_sats: candidate.fee_sats,
        block_time: candidate.block_time,
        is_already_linked: candidate.is_already_linked,
        counterparty_address: candidate.counterparty_address,
        counterparty_match: candidate.counterparty_match,
        counterparty_owned: candidate.counterparty_owned,
        provider_match: candidate.provider_match,
        wallet_destination: candidate.wallet_destination,
        consolidation: candidate.consolidation,
        change: candidate.change,
        confirmed: candidate.confirmed,
        price_deviation: candidate.price_deviation,
    }
}
fn transaction_link_txid(transaction: &ExchangeTransaction) -> Option<String> {
    transaction
        .on_chain_link
        .as_ref()
        .map(|link| link.txid.clone())
        .or_else(|| transaction.matched_tx_id.clone())
}
/// Prepare the default-currency price history once per KPI request.
/// `ensure_currency_history` is idempotent and returns immediately once the
/// stored USD series has been materialized in `target`.
async fn prepare_currency_history(prices: &PriceService, target: &str) -> Option<String> {
    if target == USD_SYMBOL {
        return None;
    }
    match prices.ensure_currency_history(target).await {
        Ok(summary) => summary.warning,
        Err(error) => Some(format!(
            "Could not prepare {target} BTC price history: {error}."
        )),
    }
}
/// Whether one ledger row needs a historical BTC price. Rows with an already
/// converted fiat consideration and no fee can reuse that value; everything
/// else is valued at the transaction timestamp.
fn needs_btc_price(transaction: &ExchangeKpiTransaction) -> bool {
    if transaction.converted_fiat_amount.is_none() {
        return true;
    }
    let fee = transaction.fee.unwrap_or(0.0).abs();
    if fee == 0.0 {
        return false;
    }
    transaction
        .fee_currency
        .as_deref()
        .is_some_and(csv::is_bitcoin_currency)
        || transaction.converted_fee_amount.is_some()
}
/// Resolve the BTC price in `target` for every transaction timestamp that
/// needs valuation. One price is resolved per UTC day and shared by all rows of
/// that day, keeping a large ledger from issuing one lookup per row.
/// `PriceService::get_price` reads the stored history first and persists any
/// missing day it resolves, so repeated requests hit the database.
async fn btc_prices(
    prices: &PriceService,
    transactions: &[ExchangeKpiTransaction],
    target: &str,
    progress: &ProgressReporter,
) -> (BTreeMap<i64, f64>, Option<String>) {
    let mut timestamps_by_day = BTreeMap::<i64, Vec<i64>>::new();
    for transaction in transactions
        .iter()
        .filter(|transaction| needs_btc_price(transaction))
    {
        let day = transaction.timestamp.div_euclid(86_400) * 86_400;
        timestamps_by_day
            .entry(day)
            .or_default()
            .push(transaction.timestamp);
    }
    if timestamps_by_day.is_empty() {
        return (BTreeMap::new(), None);
    }
    let total_days = timestamps_by_day.len() as u64;
    progress.determinate(0, total_days);
    let mut warning = prepare_currency_history(prices, target).await;
    let mut values = BTreeMap::new();
    for (index, timestamps) in timestamps_by_day.values().enumerate() {
        let Some(&representative) = timestamps.first() else {
            progress.determinate((index + 1) as u64, total_days);
            continue;
        };
        progress.indeterminate();
        match prices.get_price(target, representative).await {
            Ok(price) => {
                for timestamp in timestamps {
                    values.insert(*timestamp, price.close);
                }
            }
            Err(error) => {
                if warning.is_none() {
                    warning = Some(format!(
                        "Some ledger values could not be valued in {target}: {error}.",
                    ));
                }
            }
        }
        progress.determinate((index + 1) as u64, total_days);
    }
    (values, warning)
}
fn add_kpi_metric(metric: &mut ExchangeKpiMetric, sats: i64, fiat: Option<f64>) {
    metric.sats += sats;
    metric.fiat += fiat.unwrap_or(0.0);
    metric.count += 1;
}
fn kpis(
    transactions: &[ExchangeKpiTransaction],
    target: &str,
    btc_prices: &BTreeMap<i64, f64>,
) -> ExchangeKpis {
    let mut kpis = ExchangeKpis {
        fiat_currency: target.to_string(),
        ..ExchangeKpis::default()
    };
    for transaction in transactions {
        let sats = transaction.amount_sats.abs();
        let fiat = transaction.converted_fiat_amount.map(f64::abs).or_else(|| {
            btc_prices
                .get(&transaction.timestamp)
                .map(|price| sats_to_fiat(sats, *price))
        });
        match transaction.tx_type {
            ExchangeTxType::Buy => add_kpi_metric(&mut kpis.bought, sats, fiat),
            ExchangeTxType::Sell => add_kpi_metric(&mut kpis.sold, sats, fiat),
            ExchangeTxType::Reward => add_kpi_metric(&mut kpis.rewarded, sats, fiat),
            ExchangeTxType::Withdrawal => add_kpi_metric(&mut kpis.withdrawn, sats, fiat),
            ExchangeTxType::Deposit => add_kpi_metric(&mut kpis.deposited, sats, fiat),
            ExchangeTxType::Unknown => {}
        }
        if matches!(
            transaction.tx_type,
            ExchangeTxType::Withdrawal | ExchangeTxType::Deposit
        ) {
            kpis.onchain_total_count += 1;
            if transaction.match_state != MatchState::Unmatched {
                add_kpi_metric(&mut kpis.onchain_matched, sats, fiat);
            }
        }
        let fee = transaction.fee.unwrap_or(0.0).abs();
        if fee == 0.0 {
            continue;
        }
        kpis.fees.count += 1;
        let price = btc_prices.get(&transaction.timestamp).copied();
        if transaction
            .fee_currency
            .as_deref()
            .is_some_and(csv::is_bitcoin_currency)
        {
            let fee_sats = fee.round() as i64;
            kpis.fees.sats += fee_sats;
            kpis.fees.fiat += price
                .map(|price| sats_to_fiat(fee_sats, price))
                .unwrap_or(0.0);
        } else if let Some(fee_fiat) = transaction.converted_fee_amount.map(f64::abs) {
            kpis.fees.fiat += fee_fiat;
            if let Some(price) = price {
                kpis.fees.sats += fiat_to_sats(fee_fiat, price).unwrap_or(0);
            }
        }
    }
    kpis
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::clients::mempool::bitcoin::types::{Tx, TxStatus, TxVin, Vout};
    use crate::data::repositories::transactions as transaction_repository;
    use crate::domain::address::StoredAddress;
    const TEST_ADDRESS: &str = "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq";
    const TEST_BLOCK_TIME: i64 = 1_700_000_000;
    fn insert_stored_address(database: &Database, entity: &StoredAddress) {
        address_repository::insert_address(database, entity).unwrap(); // allow-unwrap: test setup.
    }
    fn on_chain_tx(txid: &str, output_value: i64, block_time: i64) -> Tx {
        Tx {
            txid: txid.into(),
            version: 2,
            locktime: 0,
            vin: vec![TxVin {
                txid: "funding".into(),
                vout: 0,
                prevout: None,
                scriptsig: String::new(),
                scriptsig_asm: String::new(),
                is_coinbase: false,
                sequence: 0,
            }],
            vout: vec![Vout {
                scriptpubkey: String::new(),
                scriptpubkey_asm: String::new(),
                scriptpubkey_type: "v0_p2wpkh".into(),
                scriptpubkey_address: Some(TEST_ADDRESS.into()),
                value: output_value,
            }],
            size: 100,
            weight: 400,
            fee: 250,
            status: TxStatus {
                confirmed: true,
                block_height: Some(1),
                block_hash: Some("block".into()),
                block_time: Some(block_time),
            },
        }
    }
    fn seed_on_chain_transaction(database: &Database, tx: Tx) {
        address_repository::insert_address(
            database,
            &StoredAddress {
                address: TEST_ADDRESS.into(),
                ..StoredAddress::default()
            },
        )
        .unwrap();
        transaction_repository::sync_transactions(
            database,
            TEST_ADDRESS,
            &[crate::application::transactions::transaction_record(&tx)],
            false,
        )
        .unwrap(); // allow-unwrap: test setup.
    }
    fn import_mapping() -> ImportDataMapping {
        ImportDataMapping {
            timestamp: "Date".into(),
            amount: "Amount".into(),
            currency: "Currency".into(),
            tx_type: "Type".into(),
            ..ImportDataMapping::default()
        }
    }
    fn withdrawal_draft(timestamp: i64) -> ExchangeTransactionDraft {
        ExchangeTransactionDraft {
            timestamp,
            tx_type: ExchangeTxType::Withdrawal,
            amount_sats: 100_000,
            currency: "BTC".into(),
            fiat_amount: None,
            fiat_currency: None,
            fee: None,
            fee_currency: None,
            tx_hash: None,
            description: None,
        }
    }
    fn set_minimum(service: &ExchangeService, min_match_score: f64) {
        let scoring = OnChainLinkScoringSettings {
            min_match_score,
            ..OnChainLinkScoringSettings::default()
        };
        let saved = settings_repository::save_on_chain_link_scoring(&service.database, &scoring);
        saved.unwrap(); // allow-unwrap: test setup.
    }
    fn set_loose_minimum(service: &ExchangeService) {
        set_minimum(service, 0.0);
    }
    fn save_withdrawal(
        service: &ExchangeService,
        exchange_id: i64,
        timestamp: i64,
    ) -> ExchangeTransaction {
        let request = ExchangeTransactionSaveRequest {
            exchange_id,
            transaction_id: None,
            draft: withdrawal_draft(timestamp),
            duplicate_choice: None,
        };
        let outcome = block_on(service.save_transaction(&request)).unwrap(); // allow-unwrap: test setup.
        match outcome {
            ExchangeTransactionSaveOutcome::Saved(row) => *row,
            ExchangeTransactionSaveOutcome::Duplicate(info) => {
                panic!("unexpected duplicate: {}", info.transaction_id);
            }
        }
    }
    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime.block_on(future),
            Err(error) => panic!("test runtime: {error}"),
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn kpi_transaction(
        tx_type: ExchangeTxType,
        amount_sats: i64,
        timestamp: i64,
        converted_fiat_amount: Option<f64>,
        fee: Option<f64>,
        fee_currency: Option<&str>,
        converted_fee_amount: Option<f64>,
        match_state: MatchState,
    ) -> ExchangeKpiTransaction {
        ExchangeKpiTransaction {
            timestamp,
            tx_type,
            amount_sats,
            fiat_amount: None,
            fiat_currency: None,
            fee,
            fee_currency: fee_currency.map(str::to_string),
            match_state,
            converted_fiat_amount,
            converted_fee_amount,
        }
    }
    #[test]
    fn deleting_an_empty_batch_is_rejected() {
        let service = ExchangeService::connect(Database::open_in_memory().unwrap());
        assert!(service
            .delete_accounts(&ExchangeAccountBulkTarget::Selection { ids: Vec::new() })
            .is_err());
        assert!(service
            .delete_transactions(
                1,
                &ExchangeTransactionBulkTarget::Selection { ids: Vec::new() },
            )
            .is_err());
    }
    #[test]
    fn kpis_split_btc_movements_and_value_all_fees_in_the_default_currency() {
        let timestamp = 1_700_000_000;
        let transactions = vec![
            kpi_transaction(
                ExchangeTxType::Buy,
                100_000_000,
                timestamp,
                Some(50_000.0),
                Some(2.5),
                Some("EUR"),
                Some(2.75),
                MatchState::HashMatch,
            ),
            kpi_transaction(
                ExchangeTxType::Sell,
                50_000_000,
                timestamp + 1,
                Some(30_000.0),
                None,
                None,
                None,
                MatchState::HashMatch,
            ),
            kpi_transaction(
                ExchangeTxType::Reward,
                1_000_000,
                timestamp,
                None,
                None,
                None,
                None,
                MatchState::Unmatched,
            ),
            kpi_transaction(
                ExchangeTxType::Withdrawal,
                10_000_000,
                timestamp,
                None,
                Some(10_000.0),
                Some("BTC"),
                None,
                MatchState::Unmatched,
            ),
            kpi_transaction(
                ExchangeTxType::Deposit,
                20_000_000,
                timestamp,
                None,
                None,
                None,
                None,
                MatchState::Unmatched,
            ),
            kpi_transaction(
                ExchangeTxType::Deposit,
                5_000_000,
                timestamp,
                None,
                None,
                None,
                None,
                MatchState::HashMatch,
            ),
        ];
        let prices = BTreeMap::from([(timestamp, 60_000.0)]);
        let kpis = kpis(&transactions, "USD", &prices);
        assert_eq!(kpis.bought.sats, 100_000_000);
        assert_eq!(kpis.bought.fiat, 50_000.0);
        assert_eq!(kpis.bought.count, 1);
        assert_eq!(kpis.sold.sats, 50_000_000);
        assert_eq!(kpis.sold.fiat, 30_000.0);
        assert_eq!(kpis.sold.count, 1);
        assert_eq!(kpis.rewarded.sats, 1_000_000);
        assert_eq!(kpis.rewarded.fiat, 600.0);
        assert_eq!(kpis.rewarded.count, 1);
        assert_eq!(kpis.withdrawn.sats, 10_000_000);
        assert_eq!(kpis.withdrawn.fiat, 6_000.0);
        assert_eq!(kpis.withdrawn.count, 1);
        assert_eq!(kpis.deposited.sats, 25_000_000);
        assert_eq!(kpis.deposited.fiat, 15_000.0);
        assert_eq!(kpis.deposited.count, 2);
        assert!((kpis.fees.fiat - 8.75).abs() < 1e-9);
        assert_eq!(kpis.fees.sats, 14_583);
        assert_eq!(kpis.fees.count, 2);
        assert_eq!(kpis.onchain_matched.sats, 5_000_000);
        assert_eq!(kpis.onchain_matched.fiat, 3_000.0);
        assert_eq!(kpis.onchain_matched.count, 1);
        assert_eq!(kpis.onchain_total_count, 3);
        assert_eq!(kpis.fiat_currency, "USD");
    }
    #[test]
    fn parsed_btc_fees_are_normalized_to_satoshis_at_the_import_boundary() {
        let parsed = ParsedExchangeTx {
            fingerprint: "fingerprint".into(),
            timestamp: 1_700_000_000,
            tx_type: ExchangeTxType::Buy,
            amount: 100_000_000.0,
            currency: "BTC".into(),
            fiat_amount: None,
            fiat_currency: None,
            fee: Some(0.0001),
            fee_currency: Some("BTC".into()),
            tx_hash: None,
            description: None,
            raw_data: BTreeMap::new(),
        };
        let write = write_from_parsed(&parsed);
        assert_eq!(write.fee, Some(10_000.0));
    }
    #[test]
    fn manual_btc_fees_are_normalized_to_satoshis_on_save() {
        let database = Database::open_in_memory().unwrap();
        let service = ExchangeService::connect(database);
        let account = service.create_account("Test", None).unwrap();
        let request = ExchangeTransactionSaveRequest {
            exchange_id: account.id,
            transaction_id: None,
            draft: ExchangeTransactionDraft {
                timestamp: 1_700_000_000,
                tx_type: ExchangeTxType::Buy,
                amount_sats: 100_000_000,
                currency: "BTC".into(),
                fiat_amount: None,
                fiat_currency: None,
                fee: Some(0.0001),
                fee_currency: Some("BTC".into()),
                tx_hash: None,
                description: None,
            },
            duplicate_choice: None,
        };
        let outcome = block_on(service.save_transaction(&request)).unwrap();
        match outcome {
            ExchangeTransactionSaveOutcome::Saved(row) => {
                assert_eq!(row.fee, Some(10_000.0));
            }
            ExchangeTransactionSaveOutcome::Duplicate(info) => {
                panic!("unexpected duplicate: {}", info.transaction_id);
            }
        }
    }
    #[test]
    fn import_auto_links_a_unique_amount_date_transaction() {
        let database = Database::open_in_memory().unwrap();
        seed_on_chain_transaction(
            &database,
            on_chain_tx("import-tx", 100_250, TEST_BLOCK_TIME),
        );
        let service = ExchangeService::connect(database);
        set_loose_minimum(&service);
        let mapping = import_mapping();
        let csv = "Date,Amount,Currency,Type\n2023-11-14 22:13:20,0.001,BTC,Withdrawal\n";
        let summary =
            block_on(service.import_data(None, Some("Test"), None, csv, Some(&mapping))).unwrap();
        assert_eq!(summary.inserted, 1);
        assert_eq!(summary.auto_linked, 1);
        let rows =
            exchange_repository::list_account_transactions(&service.database, summary.exchange_id)
                .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].match_state, MatchState::AmountDateMatch);
        assert_eq!(rows[0].matched_tx_id.as_deref(), Some("import-tx"));
    }
    #[test]
    fn import_detects_the_revolut_statement_and_signs_sends_negative(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let service = ExchangeService::connect(Database::open_in_memory()?);
        let csv = "Symbol,Type,Quantity,Price,Value,Fees,Date\n\
                   BTC,Buy,0.01,\"£30,000.00\",\"£300.00\",\"£2.50\",\"Jan 3, 2025, 6:18:28 PM\"\n\
                   BTC,Send,0.005,\"£30,500.00\",\"£152.50\",\"£0.50\",\"Jan 4, 2025, 9:02:11 AM\"\n\
                   ETH,Buy,0.1,\"£2,500.00\",\"£250.00\",\"£2.00\",\"Jan 5, 2025, 10:00:00 AM\"\n";
        let preview = block_on(service.preview_import_data(csv, None))?;
        assert_eq!(preview.detected_parser_id.as_deref(), Some("revolut"));
        assert_eq!(preview.parsed_count, 2);
        assert_eq!(preview.skipped_non_btc, 1);
        let summary = block_on(service.import_data(None, Some("Revolut"), None, csv, None))?;
        assert_eq!(summary.inserted, 2);
        assert_eq!(summary.skipped_non_btc, 1);
        let rows =
            exchange_repository::list_account_transactions(&service.database, summary.exchange_id)?;
        let send = rows
            .iter()
            .find(|row| row.tx_type == ExchangeTxType::Withdrawal);
        assert_eq!(send.map(|row| row.amount_sats), Some(-500_000));
        Ok(())
    }
    #[test]
    fn reconcile_links_at_most_one_row_to_a_transaction() {
        let database = Database::open_in_memory().unwrap();
        seed_on_chain_transaction(
            &database,
            on_chain_tx("shared-tx", 100_250, TEST_BLOCK_TIME),
        );
        let service = ExchangeService::connect(database);
        set_loose_minimum(&service);
        let account = service.create_account("Test", None).unwrap();
        save_withdrawal(&service, account.id, TEST_BLOCK_TIME);
        save_withdrawal(&service, account.id, TEST_BLOCK_TIME + 1);
        block_on(service.reconcile(account.id)).unwrap();
        let rows =
            exchange_repository::list_account_transactions(&service.database, account.id).unwrap();
        let matched = rows
            .iter()
            .filter(|row| row.match_state != MatchState::Unmatched)
            .count();
        assert_eq!(matched, 1);
        assert!(rows
            .iter()
            .any(|row| row.match_state == MatchState::AmountDateMatch));
    }
    #[test]
    fn reconcile_many_reconciles_each_selected_account_and_reports_missing_ones() {
        let database = Database::open_in_memory().unwrap();
        seed_on_chain_transaction(&database, on_chain_tx("batch-tx", 100_250, TEST_BLOCK_TIME));
        let service = ExchangeService::connect(database);
        set_loose_minimum(&service);
        let first = service.create_account("First", None).unwrap();
        let second = service.create_account("Second", None).unwrap();
        save_withdrawal(&service, first.id, TEST_BLOCK_TIME);
        save_withdrawal(&service, second.id, TEST_BLOCK_TIME);
        let summary = service
            .reconcile_many(&ExchangeAccountBulkTarget::Selection {
                ids: vec![first.id, second.id, first.id, 999_999],
            })
            .unwrap();
        assert_eq!(summary.reconciled, 2);
        assert_eq!(summary.failed.len(), 1);
        assert_eq!(summary.failed[0].exchange_id, 999_999);
        assert_eq!(summary.failed[0].name, None);
        for account in [&first, &second] {
            let rows =
                exchange_repository::list_account_transactions(&service.database, account.id)
                    .unwrap();
            assert!(rows
                .iter()
                .all(|row| row.match_state == MatchState::AmountDateMatch),);
        }
    }
    #[test]
    fn bulk_all_targets_listed_accounts_and_account_transactions() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let service = ExchangeService::connect(database);
        let listed = service.create_account("Listed", None).unwrap(); // allow-unwrap: test setup.
        let unlisted = service.create_account("Unlisted", None).unwrap(); // allow-unwrap: test setup.
        save_withdrawal(&service, listed.id, TEST_BLOCK_TIME);
        let deleted = service
            .delete_accounts(&ExchangeAccountBulkTarget::All)
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(deleted, 1);
        assert!(
            exchange_repository::get_account(&service.database, listed.id)
                .unwrap() // allow-unwrap: test setup.
                .is_none()
        );
        assert!(
            exchange_repository::get_account(&service.database, unlisted.id)
                .unwrap() // allow-unwrap: test setup.
                .is_some()
        );

        let account = service.create_account("Transactions", None).unwrap(); // allow-unwrap: test setup.
        save_withdrawal(&service, account.id, TEST_BLOCK_TIME);
        save_withdrawal(&service, account.id, TEST_BLOCK_TIME + 1);
        let deleted = service
            .delete_transactions(account.id, &ExchangeTransactionBulkTarget::All)
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(deleted, 2);
        assert!(
            exchange_repository::list_account_transactions(&service.database, account.id)
                .unwrap() // allow-unwrap: test setup.
                .is_empty()
        );
    }
    #[test]
    fn selection_batches_over_one_hundred_ids_are_not_rejected() {
        let service = ExchangeService::connect(Database::open_in_memory().unwrap()); // allow-unwrap: test setup.
        let deleted = service
            .delete_accounts(&ExchangeAccountBulkTarget::Selection {
                ids: (1..=101).collect(),
            })
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(deleted, 0);
    }
    #[test]
    fn reconcile_many_rejects_an_empty_selection() {
        let service = ExchangeService::connect(Database::open_in_memory().unwrap());
        assert!(service
            .reconcile_many(&ExchangeAccountBulkTarget::Selection { ids: Vec::new() })
            .is_err());
    }
    #[test]
    fn reconcile_preserves_an_unchanged_link_timestamp() {
        let database = Database::open_in_memory().unwrap();
        seed_on_chain_transaction(
            &database,
            on_chain_tx("stable-tx", 100_250, TEST_BLOCK_TIME),
        );
        let service = ExchangeService::connect(database);
        set_loose_minimum(&service);
        let account = service.create_account("Test", None).unwrap();
        let saved = save_withdrawal(&service, account.id, TEST_BLOCK_TIME);
        block_on(service.reconcile(account.id)).unwrap();
        let row = exchange_repository::get_transaction(&service.database, saved.id)
            .unwrap()
            .unwrap();
        let link = row.on_chain_link.clone().unwrap();
        let old_link = OnChainLink {
            linked_at: 1,
            ..link
        };
        exchange_repository::set_link(
            &service.database,
            account.id,
            row.id,
            row.match_state,
            row.matched_tx_id.as_deref(),
            Some(&old_link),
            false,
        )
        .unwrap();
        block_on(service.reconcile(account.id)).unwrap();
        let row = exchange_repository::get_transaction(&service.database, saved.id)
            .unwrap()
            .unwrap();
        assert_eq!(row.on_chain_link.unwrap().linked_at, 1);
    }
    #[test]
    fn manual_reuse_links_a_second_withdrawal_to_the_same_on_chain_transaction(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let database = Database::open_in_memory()?;
        let txid = "c".repeat(64);
        seed_on_chain_transaction(&database, on_chain_tx(&txid, 100_250, TEST_BLOCK_TIME));
        let service = ExchangeService::connect(database);
        let account = service.create_account("Test", None)?;
        let first = save_withdrawal(&service, account.id, TEST_BLOCK_TIME);
        let second = save_withdrawal(&service, account.id, TEST_BLOCK_TIME + 1);
        match service.link(first.id, &txid, false)? {
            ExchangeLinkOutcome::Linked(row) => {
                assert_eq!(
                    row.on_chain_link.as_ref().map(|link| link.txid.as_str()),
                    Some(txid.as_str())
                );
                assert_eq!(row.matched_tx_id.as_deref(), Some(txid.as_str()));
                assert!(!row.is_intentional_duplicate);
            }
            ExchangeLinkOutcome::Duplicate(info) => {
                panic!("unexpected duplicate: {}", info.transaction_id);
            }
        }
        match service.link(second.id, &txid, false)? {
            ExchangeLinkOutcome::Duplicate(info) => {
                assert_eq!(info.transaction_id, first.id);
            }
            ExchangeLinkOutcome::Linked(_) => {
                panic!("second withdrawal was linked without reuse permission");
            }
        }
        match service.link(second.id, &txid, true)? {
            ExchangeLinkOutcome::Linked(row) => {
                assert_eq!(row.id, second.id);
                assert_eq!(row.match_state, MatchState::ManualMatch);
                assert_eq!(row.matched_tx_id.as_deref(), Some(txid.as_str()));
                assert_eq!(
                    row.on_chain_link.as_ref().map(|link| link.txid.as_str()),
                    Some(txid.as_str())
                );
                assert!(row.is_intentional_duplicate);
            }
            ExchangeLinkOutcome::Duplicate(info) => {
                panic!("unexpected duplicate: {}", info.transaction_id);
            }
        }
        let rows = exchange_repository::list_account_transactions(&service.database, account.id)?;
        let matched = rows
            .iter()
            .filter(|row| row.matched_tx_id.as_deref() == Some(txid.as_str()))
            .count();
        assert_eq!(matched, 2);
        Ok(())
    }
    #[test]
    fn manual_link_canonicalizes_uppercase_and_whitespace_txids(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let database = Database::open_in_memory()?;
        let txid = "a".repeat(64);
        seed_on_chain_transaction(
            &database,
            on_chain_tx(&txid.to_ascii_uppercase(), 100_250, TEST_BLOCK_TIME),
        );
        let service = ExchangeService::connect(database);
        let account = service.create_account("Test", None)?;
        let row = save_withdrawal(&service, account.id, TEST_BLOCK_TIME);
        let input = format!("  {}  ", txid.to_ascii_uppercase());
        match service.link(row.id, &input, false)? {
            ExchangeLinkOutcome::Linked(linked) => {
                assert_eq!(linked.matched_tx_id.as_deref(), Some(txid.as_str()));
                assert_eq!(
                    linked.on_chain_link.as_ref().map(|link| link.txid.as_str()),
                    Some(txid.as_str())
                );
            }
            ExchangeLinkOutcome::Duplicate(info) => {
                panic!("unexpected duplicate: {}", info.transaction_id);
            }
        }
        Ok(())
    }
    #[test]
    fn manual_link_rejects_malformed_txids_before_cached_lookup(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let database = Database::open_in_memory()?;
        let service = ExchangeService::connect(database);
        let account = service.create_account("Test", None)?;
        let row = save_withdrawal(&service, account.id, TEST_BLOCK_TIME);
        let malformed = [
            String::new(),
            "short".to_string(),
            "g".repeat(64),
            "a".repeat(63),
            "a".repeat(65),
        ];
        for value in &malformed {
            match service.link(row.id, value, false) {
                Err(ExchangeServiceError::Validation(message)) => {
                    assert!(
                        message.contains("64-character hexadecimal"),
                        "unexpected validation message: {message}"
                    );
                }
                other => panic!("malformed txid was not rejected: {other:?}"),
            }
        }
        Ok(())
    }
    #[test]
    fn manual_link_keeps_the_unknown_cached_txid_error() -> Result<(), Box<dyn std::error::Error>> {
        let database = Database::open_in_memory()?;
        let service = ExchangeService::connect(database);
        let account = service.create_account("Test", None)?;
        let row = save_withdrawal(&service, account.id, TEST_BLOCK_TIME);
        let txid = "9".repeat(64);
        match service.link(row.id, &txid, false) {
            Err(ExchangeServiceError::Validation(message)) => {
                assert_eq!(message, "On-chain transaction not found.");
            }
            other => panic!("unknown txid did not keep the not-found error: {other:?}"),
        }
        Ok(())
    }
    #[test]
    fn manual_link_detects_duplicate_txids_case_insensitively(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let database = Database::open_in_memory()?;
        let txid = "b".repeat(64);
        seed_on_chain_transaction(&database, on_chain_tx(&txid, 100_250, TEST_BLOCK_TIME));
        let service = ExchangeService::connect(database);
        let account = service.create_account("Test", None)?;
        let first = save_withdrawal(&service, account.id, TEST_BLOCK_TIME);
        let second = save_withdrawal(&service, account.id, TEST_BLOCK_TIME + 1);
        assert!(matches!(
            service.link(first.id, &txid, false)?,
            ExchangeLinkOutcome::Linked(_)
        ));
        let uppercase = txid.to_ascii_uppercase();
        match service.link(second.id, &uppercase, false)? {
            ExchangeLinkOutcome::Duplicate(info) => {
                assert_eq!(info.transaction_id, first.id);
            }
            ExchangeLinkOutcome::Linked(_) => {
                panic!("differently-cased duplicate was linked without confirmation");
            }
        }
        Ok(())
    }
    #[test]
    fn reconciliation_shares_a_reused_manual_link_claim() -> Result<(), Box<dyn std::error::Error>>
    {
        let database = Database::open_in_memory()?;
        let txid = "d".repeat(64);
        seed_on_chain_transaction(&database, on_chain_tx(&txid, 100_250, TEST_BLOCK_TIME));
        let service = ExchangeService::connect(database);
        set_loose_minimum(&service);
        let account = service.create_account("Test", None)?;
        let first = save_withdrawal(&service, account.id, TEST_BLOCK_TIME);
        let second = save_withdrawal(&service, account.id, TEST_BLOCK_TIME + 1);
        let third = save_withdrawal(&service, account.id, TEST_BLOCK_TIME + 2);
        assert!(matches!(
            service.link(first.id, &txid, false)?,
            ExchangeLinkOutcome::Linked(_)
        ));
        assert!(matches!(
            service.link(second.id, &txid, true)?,
            ExchangeLinkOutcome::Linked(_)
        ));
        block_on(service.reconcile(account.id))?;
        let rows = exchange_repository::list_account_transactions(&service.database, account.id)?;
        let first_row = rows.iter().find(|row| row.id == first.id);
        assert!(first_row.is_some_and(|row| {
            row.match_state == MatchState::ManualMatch
                && row.matched_tx_id.as_deref() == Some(txid.as_str())
                && !row.is_intentional_duplicate
        }));
        let second_row = rows.iter().find(|row| row.id == second.id);
        assert!(second_row.is_some_and(|row| {
            row.match_state == MatchState::ManualMatch
                && row.matched_tx_id.as_deref() == Some(txid.as_str())
                && row.is_intentional_duplicate
        }));
        let third_row = rows.iter().find(|row| row.id == third.id);
        assert!(third_row.is_some_and(|row| {
            row.match_state == MatchState::AmountDateMatch
                && row.matched_tx_id.as_deref() == Some(txid.as_str())
                && !row.is_intentional_duplicate
        }));
        Ok(())
    }
    #[test]
    fn editing_and_clearing_a_reused_link_preserve_the_duplicate_flag(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let database = Database::open_in_memory()?;
        let txid = "e".repeat(64);
        seed_on_chain_transaction(&database, on_chain_tx(&txid, 100_250, TEST_BLOCK_TIME));
        let service = ExchangeService::connect(database);
        let account = service.create_account("Test", None)?;
        let first = save_withdrawal(&service, account.id, TEST_BLOCK_TIME);
        let second = save_withdrawal(&service, account.id, TEST_BLOCK_TIME + 1);
        let _ = service.link(first.id, &txid, false)?;
        let linked = match service.link(second.id, &txid, true)? {
            ExchangeLinkOutcome::Linked(row) => *row,
            ExchangeLinkOutcome::Duplicate(info) => {
                panic!("unexpected duplicate: {}", info.transaction_id);
            }
        };
        assert!(linked.is_intentional_duplicate);
        let edit = ExchangeTransactionSaveRequest {
            exchange_id: account.id,
            transaction_id: Some(second.id),
            draft: ExchangeTransactionDraft {
                description: Some("edited".into()),
                ..withdrawal_draft(TEST_BLOCK_TIME + 1)
            },
            duplicate_choice: None,
        };
        let edited = match block_on(service.save_transaction(&edit))? {
            ExchangeTransactionSaveOutcome::Saved(row) => *row,
            ExchangeTransactionSaveOutcome::Duplicate(info) => {
                panic!("unexpected duplicate: {}", info.transaction_id);
            }
        };
        assert!(edited.is_intentional_duplicate);
        assert_eq!(edited.match_state, MatchState::ManualMatch);
        assert_eq!(edited.matched_tx_id.as_deref(), Some(txid.as_str()));
        assert_eq!(
            edited.on_chain_link.as_ref().map(|link| link.txid.as_str()),
            Some(txid.as_str())
        );
        let cleared = service.clear_link(second.id)?;
        assert_eq!(cleared.match_state, MatchState::Unmatched);
        assert_eq!(cleared.matched_tx_id, None);
        assert!(cleared.on_chain_link.is_none());
        assert!(cleared.is_intentional_duplicate);
        Ok(())
    }
    #[test]
    fn onchain_links_candidates_and_claims_stay_scoped_to_one_account(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let database = Database::open_in_memory()?;
        let txid = "f".repeat(64);
        seed_on_chain_transaction(&database, on_chain_tx(&txid, 100_250, TEST_BLOCK_TIME));
        let service = ExchangeService::connect(database);
        set_loose_minimum(&service);
        let first_account = service.create_account("First", None)?;
        let second_account = service.create_account("Second", None)?;
        let third_account = service.create_account("Third", None)?;
        let first = save_withdrawal(&service, first_account.id, TEST_BLOCK_TIME);
        let second = save_withdrawal(&service, second_account.id, TEST_BLOCK_TIME);
        let second_peer = save_withdrawal(&service, second_account.id, TEST_BLOCK_TIME + 1);
        let third = save_withdrawal(&service, third_account.id, TEST_BLOCK_TIME);
        assert!(matches!(
            service.link(first.id, &txid, false)?,
            ExchangeLinkOutcome::Linked(_)
        ));
        let cross_candidates = service.candidates(second.id, "")?;
        assert!(cross_candidates
            .iter()
            .find(|candidate| candidate.txid.eq_ignore_ascii_case(&txid))
            .is_some_and(|candidate| !candidate.is_already_linked));
        match service.link(second.id, &txid, false)? {
            ExchangeLinkOutcome::Linked(row) => {
                assert!(!row.is_intentional_duplicate);
                assert_eq!(row.matched_tx_id.as_deref(), Some(txid.as_str()));
            }
            ExchangeLinkOutcome::Duplicate(info) => {
                panic!(
                    "cross-account link asked for duplicate confirmation: {}",
                    info.transaction_id
                );
            }
        }
        let same_candidates = service.candidates(second_peer.id, "")?;
        assert!(same_candidates
            .iter()
            .find(|candidate| candidate.txid.eq_ignore_ascii_case(&txid))
            .is_some_and(|candidate| candidate.is_already_linked));
        block_on(service.reconcile(third_account.id))?;
        block_on(service.reconcile(first_account.id))?;
        block_on(service.reconcile(second_account.id))?;
        let third_rows =
            exchange_repository::list_account_transactions(&service.database, third_account.id)?;
        assert!(third_rows.iter().any(|row| {
            row.id == third.id
                && row.match_state == MatchState::AmountDateMatch
                && row.matched_tx_id.as_deref() == Some(txid.as_str())
        }));
        for (account, row) in [(first_account, first), (second_account, second)] {
            let rows =
                exchange_repository::list_account_transactions(&service.database, account.id)?;
            assert!(rows.iter().any(|stored| {
                stored.id == row.id
                    && stored.match_state == MatchState::ManualMatch
                    && stored.matched_tx_id.as_deref() == Some(txid.as_str())
            }));
        }
        let peer = exchange_repository::get_transaction(&service.database, second_peer.id)?;
        assert!(peer.is_some_and(|row| row.match_state == MatchState::Unmatched));
        Ok(())
    }
    #[test]
    fn duplicate_save_choices_set_and_clear_the_intentional_duplicate_flag(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let database = Database::open_in_memory()?;
        let service = ExchangeService::connect(database);
        let account = service.create_account("Test", None)?;
        let draft = withdrawal_draft(TEST_BLOCK_TIME);
        let first = save_with_draft(&service, account.id, draft.clone());
        assert!(!first.is_intentional_duplicate);
        let request = |choice| ExchangeTransactionSaveRequest {
            exchange_id: account.id,
            transaction_id: None,
            draft: draft.clone(),
            duplicate_choice: choice,
        };
        match block_on(service.save_transaction(&request(None)))? {
            ExchangeTransactionSaveOutcome::Duplicate(info) => {
                assert_eq!(info.transaction_id, first.id);
            }
            ExchangeTransactionSaveOutcome::Saved(_) => {
                panic!("duplicate draft saved without a choice");
            }
        }
        let kept = match block_on(
            service.save_transaction(&request(Some(ExchangeDuplicateChoice::KeepBoth))),
        )? {
            ExchangeTransactionSaveOutcome::Saved(row) => *row,
            ExchangeTransactionSaveOutcome::Duplicate(info) => {
                panic!("unexpected duplicate: {}", info.transaction_id);
            }
        };
        assert!(kept.is_intentional_duplicate);
        let replaced = match block_on(
            service.save_transaction(&request(Some(ExchangeDuplicateChoice::Replace))),
        )? {
            ExchangeTransactionSaveOutcome::Saved(row) => *row,
            ExchangeTransactionSaveOutcome::Duplicate(info) => {
                panic!("unexpected duplicate: {}", info.transaction_id);
            }
        };
        assert!(!replaced.is_intentional_duplicate);
        Ok(())
    }
    #[test]
    fn import_extraction_validates_status_network_txid_and_address() {
        let mut raw = BTreeMap::new();
        raw.insert("Status".to_string(), "Failed".to_string());
        assert!(status_is_failed(&raw));
        raw.insert("Status".to_string(), "Completed".to_string());
        assert!(!status_is_failed(&raw));
        raw.insert("Network".to_string(), "Lightning".to_string());
        assert!(!network_is_onchain(&raw));
        raw.insert("Network".to_string(), "Bitcoin".to_string());
        assert!(network_is_onchain(&raw));

        let txid = "a".repeat(64);
        raw.insert("Transaction ID".to_string(), txid.clone());
        assert_eq!(extract_txid(&raw, None), Some(txid.clone()));

        let mut counterparty = BTreeMap::new();
        counterparty.insert("Address".to_string(), TEST_ADDRESS.to_string());
        assert_eq!(
            extract_counterparty(ExchangeTxType::Withdrawal, &counterparty, None),
            Some(TEST_ADDRESS.to_string())
        );
        assert_eq!(
            extract_counterparty(
                ExchangeTxType::Deposit,
                &BTreeMap::new(),
                Some("from bc1qinvalid to somewhere")
            ),
            None
        );
    }

    #[test]
    fn import_skips_failed_rows_and_extracts_description_txid() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let txid = "b".repeat(64);
        seed_on_chain_transaction(&database, on_chain_tx(&txid, 100_250, TEST_BLOCK_TIME));
        let service = ExchangeService::connect(database);
        let mut mapping = import_mapping();
        mapping.description = "Description".into();
        let csv = format!(
            "Date,Amount,Currency,Type,Status,Network,Address,Description\n\
             2023-11-14 22:13:20,0.001,BTC,Withdrawal,Failed,Bitcoin,{TEST_ADDRESS},{txid}\n\
             2023-11-14 22:13:21,0.001,BTC,Withdrawal,Completed,Lightning,{TEST_ADDRESS},{txid}\n\
             2023-11-14 22:13:22,0.001,BTC,Withdrawal,Completed,Bitcoin,{TEST_ADDRESS},{txid}\n"
        );
        let summary = block_on(service.import_data(None, Some("Test"), None, &csv, Some(&mapping))) // allow-unwrap: test setup.
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(summary.inserted, 1);
        assert_eq!(summary.auto_linked, 1);
        let rows =
            exchange_repository::list_account_transactions(&service.database, summary.exchange_id)
                .unwrap(); // allow-unwrap: test setup.
        assert_eq!(rows[0].tx_hash.as_deref(), Some(txid.as_str()));
        assert_eq!(rows[0].match_state, MatchState::HashMatch);
    }

    #[test]
    fn import_counts_counterparty_reuse_across_the_batch() {
        const EXTERNAL_COUNTERPARTY: &str = "1BoatSLRHtKNngkdXEeobR76b53LETtpyT";
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: TEST_ADDRESS.into(),
                wallet_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let transaction = Tx {
            txid: "c".repeat(64),
            version: 2,
            locktime: 0,
            vin: vec![TxVin {
                txid: "funding".into(),
                vout: 0,
                prevout: Some(Vout {
                    scriptpubkey: String::new(),
                    scriptpubkey_asm: String::new(),
                    scriptpubkey_type: "v0_p2wpkh".into(),
                    scriptpubkey_address: Some(TEST_ADDRESS.into()),
                    value: 100_250,
                }),
                scriptsig: String::new(),
                scriptsig_asm: String::new(),
                is_coinbase: false,
                sequence: 0,
            }],
            vout: vec![Vout {
                scriptpubkey: String::new(),
                scriptpubkey_asm: String::new(),
                scriptpubkey_type: "v0_p2wpkh".into(),
                scriptpubkey_address: Some(EXTERNAL_COUNTERPARTY.into()),
                value: 100_000,
            }],
            size: 100,
            weight: 400,
            fee: 250,
            status: TxStatus {
                confirmed: true,
                block_height: Some(1),
                block_hash: Some("block".into()),
                block_time: Some(TEST_BLOCK_TIME),
            },
        };
        transaction_repository::sync_transactions(
            &database,
            TEST_ADDRESS,
            &[crate::application::transactions::transaction_record(
                &transaction,
            )],
            false,
        )
        .unwrap(); // allow-unwrap: test setup.
        let service = ExchangeService::connect(database);
        // Between the unfamiliar first row and the reused second row.
        set_minimum(&service, 0.7);
        let mapping = import_mapping();
        let first = TEST_BLOCK_TIME + 907_200;
        let csv = format!(
            "Date,Amount,Currency,Type,Address\n\
             {},0.001,BTC,Withdrawal,{EXTERNAL_COUNTERPARTY}\n\
             {},0.001,BTC,Withdrawal,{EXTERNAL_COUNTERPARTY}\n",
            civil_time::format_datetime(first),
            civil_time::format_datetime(first + 1),
        );
        let summary =
            block_on(service.import_data(None, Some("Reuse"), None, &csv, Some(&mapping))) // allow-unwrap: test setup.
                .unwrap(); // allow-unwrap: test setup.
        assert_eq!(summary.inserted, 2);
        assert_eq!(summary.auto_linked, 1);
        let rows =
            exchange_repository::list_account_transactions(&service.database, summary.exchange_id)
                .unwrap(); // allow-unwrap: test setup.
        let first_row = rows.iter().find(|row| row.timestamp == first).unwrap(); // allow-unwrap: test setup.
        let second_row = rows.iter().find(|row| row.timestamp == first + 1).unwrap(); // allow-unwrap: test setup.
        assert_eq!(first_row.match_state, MatchState::Unmatched);
        assert_eq!(second_row.match_state, MatchState::AmountDateMatch);
    }

    fn save_with_draft(
        service: &ExchangeService,
        account_id: i64,
        draft: ExchangeTransactionDraft,
    ) -> ExchangeTransaction {
        let request = ExchangeTransactionSaveRequest {
            exchange_id: account_id,
            transaction_id: None,
            draft,
            duplicate_choice: None,
        };
        let outcome = block_on(service.save_transaction(&request)).unwrap(); // allow-unwrap: test setup.
        match outcome {
            ExchangeTransactionSaveOutcome::Saved(row) => *row,
            ExchangeTransactionSaveOutcome::Duplicate(info) => {
                panic!("unexpected duplicate: {}", info.transaction_id);
            }
        }
    }
    #[test]
    fn gap_addresses_prefer_the_validated_counterparty() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let service = ExchangeService::connect(database);
        let account = service.create_account("Test", Some(1)).unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &service.database,
            &StoredAddress {
                address: "bc1qprovider".to_string(),
                exchange_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let transaction = save_withdrawal(&service, account.id, TEST_BLOCK_TIME);
        service
            .database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute(
                "UPDATE exchange_transactions SET raw_data = ?1 WHERE id = ?2",
                rusqlite::params![
                    serde_json::json!({ "Address": TEST_ADDRESS }).to_string(),
                    transaction.id
                ],
            )
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            service.link_gap_addresses(&transaction).unwrap(), // allow-unwrap: test setup.
            [TEST_ADDRESS.to_string(), "bc1qprovider".to_string()],
        );
    }
    #[test]
    fn gap_addresses_include_wallets_after_provider_and_dedupe() {
        const WALLET_ADDRESS: &str = "1BoatSLRHtKNngkdXEeobR76b53LETtpyT";
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let service = ExchangeService::connect(database);
        let account = service.create_account("Test", Some(1)).unwrap(); // allow-unwrap: test setup.
        for entity in [
            StoredAddress {
                address: "bc1qprovider".to_string(),
                exchange_id: Some(1),
                ..StoredAddress::default()
            },
            StoredAddress {
                address: WALLET_ADDRESS.to_string(),
                wallet_id: Some(1),
                ..StoredAddress::default()
            },
            StoredAddress {
                address: TEST_ADDRESS.to_string(),
                wallet_id: Some(1),
                ..StoredAddress::default()
            },
        ] {
            insert_stored_address(&service.database, &entity);
        }
        let transaction = save_withdrawal(&service, account.id, TEST_BLOCK_TIME);
        service
            .database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute(
                "UPDATE exchange_transactions SET raw_data = ?1 WHERE id = ?2",
                rusqlite::params![
                    serde_json::json!({ "Address": TEST_ADDRESS }).to_string(),
                    transaction.id
                ],
            )
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            service.link_gap_addresses(&transaction).unwrap(), // allow-unwrap: test setup.
            [
                TEST_ADDRESS.to_string(),
                "bc1qprovider".to_string(),
                WALLET_ADDRESS.to_string(),
            ],
        );
    }
    #[test]
    fn gap_bands_are_narrow_to_wide_and_clipped_to_the_candidate_window() {
        let timestamp = 1_700_000_000;
        let scoring = OnChainLinkScoringSettings::default();
        assert_eq!(
            gap_search_bands(timestamp, &scoring),
            [
                (timestamp - 6 * 3_600, timestamp + 6 * 3_600),
                (timestamp - 24 * 3_600, timestamp + 24 * 3_600),
                (timestamp - 168 * 3_600, timestamp + 168 * 3_600),
                (timestamp - 504 * 3_600, timestamp + 504 * 3_600),
            ],
        );
        let narrow = OnChainLinkScoringSettings {
            timestamp_tolerance_hours: 1.0,
            ..scoring
        };
        assert_eq!(
            gap_search_bands(timestamp, &narrow),
            [(timestamp - 3 * 3_600, timestamp + 3 * 3_600)],
        );
    }
    #[test]
    fn page_size_clamp_allows_the_largest_table_option() {
        assert_eq!(super::MAX_PAGE_SIZE, 500);
    }
    #[test]
    fn gap_addresses_fall_back_to_provider_addresses() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let service = ExchangeService::connect(database);
        let account = service.create_account("Test", Some(1)).unwrap(); // allow-unwrap: test setup.
        for value in ["bc1qz", "bc1qa"] {
            address_repository::insert_address(
                &service.database,
                &StoredAddress {
                    address: value.to_string(),
                    exchange_id: Some(1),
                    ..StoredAddress::default()
                },
            )
            .unwrap(); // allow-unwrap: test setup.
        }
        let transaction = save_withdrawal(&service, account.id, TEST_BLOCK_TIME);
        assert_eq!(
            service.link_gap_addresses(&transaction).unwrap(), // allow-unwrap: test setup.
            ["bc1qa".to_string(), "bc1qz".to_string()],
        );
    }
    #[test]
    fn gap_addresses_reject_a_row_without_a_source() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let service = ExchangeService::connect(database);
        let account = service.create_account("Manual", None).unwrap(); // allow-unwrap: test setup.
        let transaction = save_withdrawal(&service, account.id, TEST_BLOCK_TIME);
        let error = service.link_gap_addresses(&transaction).unwrap_err(); // allow-unwrap: test setup.
        assert!(error.to_string().contains("no counterparty address"));
    }
    #[test]
    fn cached_exact_gap_index_returns_without_network() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let txid = "a".repeat(64);
        seed_on_chain_transaction(&database, on_chain_tx(&txid, 100_000, TEST_BLOCK_TIME));
        let service = ExchangeService::connect(database);
        let account = service.create_account("Test", None).unwrap(); // allow-unwrap: test setup.
        let draft = ExchangeTransactionDraft {
            tx_hash: Some(txid.clone()),
            ..withdrawal_draft(TEST_BLOCK_TIME)
        };
        let transaction = save_with_draft(&service, account.id, draft);
        assert_eq!(transaction.tx_hash.as_deref(), Some(txid.as_str()));
        assert!(
            exchange_repository::load_on_chain_transaction(&service.database, &txid)
                .unwrap() // allow-unwrap: test setup.
                .is_some()
        );
        let summary = block_on(service.index_link_gap(transaction.id)).unwrap(); // allow-unwrap: test setup.
        assert_eq!(summary.source, ExchangeGapIndexSource::Exact);
        assert_eq!(summary.fetched, 1);
        assert_eq!(summary.inserted, 0);
        assert!(summary.failures.is_empty());
    }
    fn collecting_reporter() -> (
        ProgressReporter,
        std::sync::Arc<std::sync::Mutex<Vec<crate::domain::ProgressUpdate>>>,
    ) {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&seen);
        let reporter = ProgressReporter::new(move |update| {
            if let Ok(mut updates) = sink.lock() {
                updates.push(update);
            }
        });
        (reporter, seen)
    }
    fn collected(
        seen: &std::sync::Arc<std::sync::Mutex<Vec<crate::domain::ProgressUpdate>>>,
    ) -> Vec<crate::domain::ProgressUpdate> {
        seen.lock()
            .map(|updates| updates.clone())
            .unwrap_or_default()
    }
    #[test]
    fn reconcile_many_reports_account_progress_including_missing_accounts() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        seed_on_chain_transaction(
            &database,
            on_chain_tx("batch-progress", 100_250, TEST_BLOCK_TIME),
        );
        let setup = ExchangeService::connect(database.clone());
        set_loose_minimum(&setup);
        let first = setup.create_account("First", None).unwrap(); // allow-unwrap: test setup.
        let second = setup.create_account("Second", None).unwrap(); // allow-unwrap: test setup.
        save_withdrawal(&setup, first.id, TEST_BLOCK_TIME);
        save_withdrawal(&setup, second.id, TEST_BLOCK_TIME);
        let (reporter, seen) = collecting_reporter();
        let service = ExchangeService::connect(database).with_progress(reporter);
        let summary = service
            .reconcile_many(&ExchangeAccountBulkTarget::Selection {
                ids: vec![first.id, second.id, first.id, 999_999],
            })
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(summary.reconciled, 2);
        assert_eq!(summary.failed.len(), 1);
        use crate::domain::ProgressUpdate;
        assert_eq!(
            collected(&seen),
            vec![
                ProgressUpdate::determinate(0, 3),
                ProgressUpdate::determinate(1, 3),
                ProgressUpdate::determinate(2, 3),
                ProgressUpdate::determinate(3, 3),
                ProgressUpdate::determinate(3, 3),
            ]
        );
    }
    #[test]
    fn reconcile_account_reports_transaction_progress_including_manual_skips() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        seed_on_chain_transaction(
            &database,
            on_chain_tx("account-progress", 100_250, TEST_BLOCK_TIME),
        );
        let setup = ExchangeService::connect(database.clone());
        set_loose_minimum(&setup);
        let account = setup.create_account("Test", None).unwrap(); // allow-unwrap: test setup.
        let first = save_withdrawal(&setup, account.id, TEST_BLOCK_TIME);
        save_withdrawal(&setup, account.id, TEST_BLOCK_TIME + 1);
        exchange_repository::set_link(
            &database,
            account.id,
            first.id,
            MatchState::ManualMatch,
            Some("manual-progress-tx"),
            Some(&OnChainLink {
                txid: "manual-progress-tx".to_string(),
                local_addresses: Vec::new(),
                source: OnChainLinkSource::Manual,
                linked_at: 1,
            }),
            false,
        )
        .unwrap(); // allow-unwrap: test setup.
        let (reporter, seen) = collecting_reporter();
        let service = ExchangeService::connect(database).with_progress(reporter);
        block_on(service.reconcile(account.id)).unwrap(); // allow-unwrap: test setup.
        use crate::domain::ProgressUpdate;
        assert_eq!(
            collected(&seen),
            vec![
                ProgressUpdate::indeterminate(),
                ProgressUpdate::determinate(0, 2),
                ProgressUpdate::determinate(1, 2),
                ProgressUpdate::determinate(2, 2),
                ProgressUpdate::determinate(2, 2),
            ]
        );
    }
    #[test]
    fn csv_import_reports_row_progress_and_finishes_after_commit() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let (reporter, seen) = collecting_reporter();
        let service = ExchangeService::connect(database).with_progress(reporter);
        set_loose_minimum(&service);
        let mapping = import_mapping();
        let csv = "Date,Amount,Currency,Type,Status\n\
                   2023-11-14 22:13:20,0.001,BTC,Withdrawal,Completed\n\
                   2023-11-14 22:13:20,0.001,BTC,Withdrawal,Completed\n\
                   2023-11-14 22:13:21,0.002,BTC,Withdrawal,Failed\n";
        let summary =
            block_on(service.import_data(None, Some("Progress"), None, csv, Some(&mapping)))
                .unwrap(); // allow-unwrap: test setup.
        assert_eq!(summary.inserted, 1);
        assert_eq!(summary.duplicates, 1);
        use crate::domain::ProgressUpdate;
        assert_eq!(
            collected(&seen),
            vec![
                ProgressUpdate::determinate(0, 3),
                ProgressUpdate::determinate(1, 3),
                ProgressUpdate::determinate(2, 3),
                ProgressUpdate::determinate(3, 3),
                ProgressUpdate::determinate(3, 3),
            ]
        );
    }
    #[test]
    fn csv_preview_reports_conversion_value_progress() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        settings_repository::save_default_fiat_currency(&database, "USD").unwrap(); // allow-unwrap: test setup.
        let (reporter, seen) = collecting_reporter();
        let service = ExchangeService::connect(database).with_progress(reporter);
        let mut mapping = import_mapping();
        mapping.fiat_amount = "Fiat Amount".into();
        mapping.fiat_currency = "Fiat Currency".into();
        let csv = "Date,Amount,Currency,Type,Fiat Amount,Fiat Currency\n\
                   2023-11-14 22:13:20,0.001,BTC,Withdrawal,100,USD\n\
                   2023-11-14 22:13:21,0.002,BTC,Deposit,200,USD\n";
        let preview = block_on(service.preview_import_data(csv, Some(&mapping))).unwrap(); // allow-unwrap: test setup.
        assert_eq!(preview.parsed_count, 2);
        use crate::domain::ProgressUpdate;
        assert_eq!(
            collected(&seen),
            vec![
                ProgressUpdate::determinate(0, 2),
                ProgressUpdate::determinate(1, 2),
                ProgressUpdate::determinate(2, 2),
                ProgressUpdate::determinate(2, 2),
            ]
        );
    }
    #[test]
    fn kpi_btc_price_lookup_reports_day_progress_without_network() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let timestamp = civil_time::epoch_seconds(2026, 7, 1, 12, 0, 0);
        let close_time = crate::domain::price::daily_close_time(timestamp);
        crate::data::repositories::prices::store_price(
            &database,
            &crate::domain::price::Price {
                symbol: "USD".to_string(),
                close_time,
                close: 60_000.0,
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let prices = PriceService::connect(database);
        let transactions = vec![kpi_transaction(
            ExchangeTxType::Buy,
            100_000_000,
            timestamp,
            None,
            None,
            None,
            None,
            MatchState::Unmatched,
        )];
        let (reporter, seen) = collecting_reporter();
        let (values, warning) = block_on(btc_prices(&prices, &transactions, "USD", &reporter));
        assert_eq!(warning, None);
        assert_eq!(values.get(&timestamp), Some(&60_000.0));
        use crate::domain::ProgressUpdate;
        assert_eq!(
            collected(&seen),
            vec![
                ProgressUpdate::determinate(0, 1),
                ProgressUpdate::indeterminate(),
                ProgressUpdate::determinate(1, 1),
            ]
        );
    }
}
