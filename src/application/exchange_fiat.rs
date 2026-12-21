//! Historical fiat conversion for exchange ledger values.
//!
//! The current default currency is resolved from Settings. All conversions
//! go through a persistent rate cache; network calls happen outside any
//! SQLite guard and failures degrade to a warning rather than failing the
//! page.
use crate::application::ProgressReporter;
use crate::clients::frankfurter::{Frankfurter, FrankfurterConfig, RatesQuery};
use crate::data::repositories::{fiat_rates as rate_repository, settings as settings_repository};
use crate::data::{Database, DatabaseError};
use crate::domain::civil_time;
use crate::domain::exchange::{csv, ExchangeKpiTransaction, ExchangeTransaction};
use crate::domain::price::{normalize_default_symbol, USD_SYMBOL};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::time::Duration;
const MAX_RANGE_DAYS: i64 = 366;
type CachedFiatRateRow = (String, String, String, f64);
fn rate_range_chunks(start: &str, end: &str) -> Result<Vec<(i64, i64)>, String> {
    let start_day =
        civil_time::parse_date(start).ok_or_else(|| "invalid start date".to_string())?;
    let end_day = civil_time::parse_date(end).ok_or_else(|| "invalid end date".to_string())?;
    let mut chunks = Vec::new();
    let mut cursor = start_day;
    while cursor <= end_day {
        let chunk_end = (cursor + MAX_RANGE_DAYS * 86_400).min(end_day);
        chunks.push((cursor, chunk_end));
        cursor = chunk_end + 86_400;
    }
    Ok(chunks)
}
async fn fetch_rate_ranges_with<F, Fut, S>(
    progress: &ProgressReporter,
    chunks: &[(i64, i64)],
    mut fetch_chunk: F,
    mut store_chunk: S,
) -> Result<(), String>
where
    F: FnMut(i64, i64) -> Fut,
    Fut: Future<Output = Result<Vec<CachedFiatRateRow>, String>>,
    S: FnMut(Vec<CachedFiatRateRow>) -> Result<(), String>,
{
    let total = chunks.len() as u64;
    if total == 0 {
        return Ok(());
    }
    progress.determinate(0, total);
    for (index, &(chunk_start, chunk_end)) in chunks.iter().enumerate() {
        progress.indeterminate();
        let cached = fetch_chunk(chunk_start, chunk_end).await?;
        store_chunk(cached)?;
        progress.determinate((index + 1) as u64, total);
    }
    Ok(())
}
async fn fetch_missing_pairs_with<F, Fut>(
    progress: &ProgressReporter,
    pairs: &[(String, String)],
    mut fetch_pair: F,
) -> Vec<((String, String), Result<Option<(String, f64)>, String>)>
where
    F: FnMut(&str, &str) -> Fut,
    Fut: Future<Output = Result<Option<(String, f64)>, String>>,
{
    let total = pairs.len() as u64;
    if total == 0 {
        return Vec::new();
    }
    progress.determinate(0, total);
    let mut outcomes = Vec::with_capacity(pairs.len());
    for (index, (base, date)) in pairs.iter().enumerate() {
        progress.indeterminate();
        let outcome = fetch_pair(base, date).await;
        outcomes.push(((base.clone(), date.clone()), outcome));
        progress.determinate((index + 1) as u64, total);
    }
    outcomes
}
/// One fiat value that needs conversion.
#[derive(Debug, Clone, PartialEq)]
pub struct FiatValue {
    pub timestamp: i64,
    pub amount: f64,
    pub currency: String,
}
/// Which derived field of one transaction a conversion result belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FiatField {
    Amount,
    Fee,
}
/// Conversion service for exchange rows and CSV previews.
#[derive(Clone)]
pub struct ExchangeFiatService {
    database: Database,
    frankfurter: Frankfurter,
    progress: ProgressReporter,
}
impl ExchangeFiatService {
    pub fn connect(database: Database) -> Self {
        Self {
            database,
            frankfurter: Frankfurter::new(FrankfurterConfig {
                timeout: Some(Duration::from_secs(
                    crate::security::policy::current().external_timeout_secs,
                )),
                max_response_bytes: crate::security::policy::current().external_response_max_bytes
                    as usize,
                ..FrankfurterConfig::default()
            }),
            progress: ProgressReporter::none(),
        }
    }
    pub(crate) fn with_progress(mut self, progress: ProgressReporter) -> Self {
        self.progress = progress;
        self
    }
    /// The current default currency, falling back to USD.
    pub fn target_currency(&self) -> Result<String, DatabaseError> {
        let symbol = settings_repository::load_default_fiat_currency(&self.database)?;
        Ok(normalize_default_symbol(&symbol))
    }
    /// Convert values into `target`, returning one entry per input value.
    pub async fn convert_values(
        &self,
        target: &str,
        values: &[FiatValue],
    ) -> (Vec<Option<f64>>, Option<String>) {
        let target = if target.trim().is_empty() {
            USD_SYMBOL.to_string()
        } else {
            target.trim().to_ascii_uppercase()
        };
        if values.is_empty() {
            return (Vec::new(), None);
        }
        let value_total = values.len() as u64;
        self.progress.determinate(0, value_total);
        let mut warning: Option<String> = None;
        let mut rates: HashMap<(String, String), f64> = HashMap::new();
        let mut missing: HashSet<(String, String)> = HashSet::new();
        for (index, value) in values.iter().enumerate() {
            let base = value.currency.trim().to_ascii_uppercase();
            if !base.is_empty() {
                let date = civil_time::format_date(value.timestamp);
                if base == target {
                    rates.insert((base, date), 1.0);
                } else {
                    match rate_repository::latest_rate(&self.database, &base, &target, &date) {
                        Ok(Some(rate)) => {
                            rates.insert((base, date), rate.rate);
                        }
                        Ok(None) => {
                            missing.insert((base, date));
                        }
                        Err(error) => {
                            warning =
                                Some(format!("Could not read cached exchange rates: {error}"));
                        }
                    }
                }
            }
            self.progress.determinate((index + 1) as u64, value_total);
        }
        if !missing.is_empty() {
            let mut bases: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for (base, date) in &missing {
                bases.entry(base.clone()).or_default().push(date.clone());
            }
            let base_total = bases.len() as u64;
            for (base_index, (base, mut dates)) in bases.into_iter().enumerate() {
                dates.sort();
                dates.dedup();
                let range_start = dates.first().cloned().unwrap_or_default();
                let range_end = dates.last().cloned().unwrap_or_default();
                if let Err(error) = self
                    .fetch_rate_ranges(&target, &base, &range_start, &range_end)
                    .await
                {
                    warning = Some(format!(
                        "Some historical exchange rates could not be loaded: {error}",
                    ));
                }
                for date in &dates {
                    if let Ok(Some(rate)) =
                        rate_repository::latest_rate(&self.database, &base, &target, date)
                    {
                        rates.insert((base.clone(), date.clone()), rate.rate);
                    }
                }
                self.progress
                    .determinate((base_index + 1) as u64, base_total);
            }
            let mut still_missing = missing
                .iter()
                .filter(|(base, date)| !rates.contains_key(&(base.clone(), date.clone())))
                .cloned()
                .collect::<Vec<_>>();
            still_missing.sort();
            let rates_client = self.frankfurter.rates.clone();
            let outcomes =
                fetch_missing_pairs_with(&self.progress, &still_missing, |base, date| {
                    let rates_client = rates_client.clone();
                    let target = target.clone();
                    let base = base.to_string();
                    let date = date.to_string();
                    async move {
                        match rates_client
                            .get_rate(&target, &base, Some(&date), &[])
                            .await
                        {
                            Ok(rate) if rate.rate > 0.0 => Ok(Some((rate.date, 1.0 / rate.rate))),
                            Ok(_) => Ok(None),
                            Err(error) => Err(error.to_string()),
                        }
                    }
                })
                .await;
            for ((base, date), outcome) in outcomes {
                match outcome {
                    Ok(Some((rate_date, converted))) => {
                        if let Err(error) = rate_repository::upsert_rate(
                            &self.database,
                            &base,
                            &target,
                            &rate_date,
                            converted,
                            civil_time::now_epoch_seconds(),
                        ) {
                            warning = Some(format!("Could not cache an exchange rate: {error}"));
                        }
                        if let Ok(Some(cached)) =
                            rate_repository::latest_rate(&self.database, &base, &target, &date)
                        {
                            rates.insert((base, date), cached.rate);
                        }
                    }
                    Ok(None) => {
                        warning = Some("An exchange rate was invalid and was skipped.".to_string());
                    }
                    Err(error) => {
                        warning = Some(format!(
                            "Some historical exchange rates could not be loaded: {error}",
                        ));
                    }
                }
            }
        }
        let converted = values
            .iter()
            .map(|value| {
                let base = value.currency.trim().to_ascii_uppercase();
                if base.is_empty() {
                    return None;
                }
                let date = civil_time::format_date(value.timestamp);
                rates
                    .get(&(base.clone(), date))
                    .copied()
                    .map(|rate| value.amount * rate)
            })
            .collect();
        self.progress.determinate(value_total, value_total);
        (converted, warning)
    }
    async fn fetch_rate_ranges(
        &self,
        target: &str,
        source: &str,
        start: &str,
        end: &str,
    ) -> Result<(), String> {
        let chunks = rate_range_chunks(start, end)?;
        let rates_client = self.frankfurter.rates.clone();
        fetch_rate_ranges_with(
            &self.progress,
            &chunks,
            |chunk_start, chunk_end| {
                let query = RatesQuery {
                    base: Some(target.to_string()),
                    quotes: vec![source.to_string()],
                    from: Some(civil_time::format_date(chunk_start)),
                    to: Some(civil_time::format_date(chunk_end)),
                    ..RatesQuery::default()
                };
                let rates_client = rates_client.clone();
                async move {
                    let response = rates_client
                        .get_rates(query)
                        .await
                        .map_err(|error| error.to_string())?;
                    Ok(response
                        .into_iter()
                        .filter(|rate| rate.rate > 0.0)
                        .map(|rate| {
                            (
                                rate.quote.to_ascii_uppercase(),
                                rate.base.to_ascii_uppercase(),
                                rate.date,
                                1.0 / rate.rate,
                            )
                        })
                        .collect())
                }
            },
            |cached| {
                rate_repository::upsert_rates(
                    &self.database,
                    &cached,
                    civil_time::now_epoch_seconds(),
                )
                .map_err(|error| error.to_string())
            },
        )
        .await
    }
    /// Convert every fiat amount and fiat fee in place and return the warning,
    /// if any. BTC/XBT fees are left untouched: the table renders them as
    /// BTC, not as a fiat conversion.
    pub async fn convert_transactions(
        &self,
        transactions: &mut [ExchangeTransaction],
    ) -> Option<String> {
        let target = self.target_currency().ok()?;
        for transaction in transactions.iter_mut() {
            transaction.converted_fiat_amount = None;
            transaction.converted_fiat_currency = None;
            transaction.converted_fee_amount = None;
            transaction.converted_fee_currency = None;
        }
        let mut values = Vec::new();
        let mut assignments = Vec::new();
        for (index, transaction) in transactions.iter().enumerate() {
            if let (Some(amount), Some(currency)) = (
                transaction.fiat_amount,
                transaction.fiat_currency.as_deref(),
            ) {
                values.push(FiatValue {
                    timestamp: transaction.timestamp,
                    amount,
                    currency: currency.to_string(),
                });
                assignments.push((index, FiatField::Amount));
            }
            if let (Some(fee), Some(currency)) =
                (transaction.fee, transaction.fee_currency.as_deref())
            {
                if !csv::is_bitcoin_currency(currency) {
                    values.push(FiatValue {
                        timestamp: transaction.timestamp,
                        amount: fee,
                        currency: currency.to_string(),
                    });
                    assignments.push((index, FiatField::Fee));
                }
            }
        }
        if values.is_empty() {
            return None;
        }
        let value_total = values.len() as u64;
        let (converted, warning) = self.convert_values(&target, &values).await;
        let mut processed = 0u64;
        for ((index, field), value) in assignments.into_iter().zip(converted) {
            if let Some(value) = value {
                match field {
                    FiatField::Amount => {
                        transactions[index].converted_fiat_amount = Some(value);
                        transactions[index].converted_fiat_currency = Some(target.clone());
                    }
                    FiatField::Fee => {
                        transactions[index].converted_fee_amount = Some(value);
                        transactions[index].converted_fee_currency = Some(target.clone());
                    }
                }
            }
            processed += 1;
            self.progress.determinate(processed, value_total);
        }
        self.progress.determinate(value_total, value_total);
        warning
    }
    /// Convert the fiat amounts and fiat fees of the lean KPI projection into
    /// `target` and return the warning, if any. BTC/XBT fees stay satoshis.
    pub async fn convert_kpi_transactions(
        &self,
        target: &str,
        transactions: &mut [ExchangeKpiTransaction],
    ) -> Option<String> {
        for transaction in transactions.iter_mut() {
            transaction.converted_fiat_amount = None;
            transaction.converted_fee_amount = None;
        }
        let mut values = Vec::new();
        let mut assignments = Vec::new();
        for (index, transaction) in transactions.iter().enumerate() {
            if let (Some(amount), Some(currency)) = (
                transaction.fiat_amount,
                transaction.fiat_currency.as_deref(),
            ) {
                values.push(FiatValue {
                    timestamp: transaction.timestamp,
                    amount,
                    currency: currency.to_string(),
                });
                assignments.push((index, FiatField::Amount));
            }
            if let (Some(fee), Some(currency)) =
                (transaction.fee, transaction.fee_currency.as_deref())
            {
                if !csv::is_bitcoin_currency(currency) {
                    values.push(FiatValue {
                        timestamp: transaction.timestamp,
                        amount: fee,
                        currency: currency.to_string(),
                    });
                    assignments.push((index, FiatField::Fee));
                }
            }
        }
        if values.is_empty() {
            return None;
        }
        let value_total = values.len() as u64;
        let (converted, warning) = self.convert_values(target, &values).await;
        let mut processed = 0u64;
        for ((index, field), value) in assignments.into_iter().zip(converted) {
            if let Some(value) = value {
                match field {
                    FiatField::Amount => {
                        transactions[index].converted_fiat_amount = Some(value);
                    }
                    FiatField::Fee => transactions[index].converted_fee_amount = Some(value),
                }
            }
            processed += 1;
            self.progress.determinate(processed, value_total);
        }
        self.progress.determinate(value_total, value_total);
        warning
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::repositories::fiat_rates as rate_repository;
    use crate::data::repositories::settings as settings_repository;
    use crate::domain::exchange::{ExchangeTxType, MatchState};
    use std::collections::BTreeMap;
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
            std::task::Poll::Pending => panic!("test future must not pend"),
        }
    }
    fn transaction(
        timestamp: i64,
        fiat_amount: Option<f64>,
        fiat_currency: Option<&str>,
        fee: Option<f64>,
        fee_currency: Option<&str>,
    ) -> ExchangeTransaction {
        ExchangeTransaction {
            id: 1,
            exchange_id: 1,
            fingerprint: "fingerprint".into(),
            timestamp,
            tx_type: ExchangeTxType::Buy,
            amount_sats: 100_000_000,
            currency: "BTC".into(),
            fiat_amount,
            fiat_currency: fiat_currency.map(str::to_string),
            converted_fiat_amount: None,
            converted_fiat_currency: None,
            converted_fee_amount: None,
            converted_fee_currency: None,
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
    }
    #[test]
    fn converts_fiat_amounts_and_fiat_fees_to_the_default_currency() {
        let database = Database::open_in_memory().unwrap();
        settings_repository::save_default_fiat_currency(&database, "USD").unwrap();
        let timestamp = civil_time::epoch_seconds(2026, 3, 25, 12, 0, 0);
        let date = civil_time::format_date(timestamp);
        rate_repository::upsert_rate(&database, "EUR", "USD", &date, 1.1, 0).unwrap();
        let service = ExchangeFiatService::connect(database);
        let mut transaction =
            transaction(timestamp, Some(100.0), Some("EUR"), Some(2.0), Some("EUR"));
        let warning =
            block_on(service.convert_transactions(std::slice::from_mut(&mut transaction)));
        assert_eq!(warning, None);
        assert!((transaction.converted_fiat_amount.unwrap() - 110.0).abs() < 1e-9);
        assert_eq!(transaction.converted_fiat_currency.as_deref(), Some("USD"));
        assert!((transaction.converted_fee_amount.unwrap() - 2.2).abs() < 1e-9);
        assert_eq!(transaction.converted_fee_currency.as_deref(), Some("USD"));
    }
    #[test]
    fn converts_lean_kpi_rows_in_the_default_currency() {
        let database = Database::open_in_memory().unwrap();
        let timestamp = civil_time::epoch_seconds(2026, 3, 25, 12, 0, 0);
        let date = civil_time::format_date(timestamp);
        rate_repository::upsert_rate(&database, "EUR", "USD", &date, 1.1, 0).unwrap();
        let service = ExchangeFiatService::connect(database);
        let mut row = ExchangeKpiTransaction {
            timestamp,
            tx_type: ExchangeTxType::Buy,
            amount_sats: 100_000_000,
            fiat_amount: Some(100.0),
            fiat_currency: Some("EUR".into()),
            fee: Some(2.0),
            fee_currency: Some("EUR".into()),
            match_state: MatchState::Unmatched,
            converted_fiat_amount: None,
            converted_fee_amount: None,
        };
        let warning =
            block_on(service.convert_kpi_transactions("USD", std::slice::from_mut(&mut row)));
        assert_eq!(warning, None);
        assert!((row.converted_fiat_amount.unwrap() - 110.0).abs() < 1e-9);
        assert!((row.converted_fee_amount.unwrap() - 2.2).abs() < 1e-9);
    }
    #[test]
    fn leaves_btc_fees_in_btc() {
        let database = Database::open_in_memory().unwrap();
        let service = ExchangeFiatService::connect(database);
        let mut transaction = transaction(1_000, None, None, Some(5_000.0), Some("BTC"));
        let warning =
            block_on(service.convert_transactions(std::slice::from_mut(&mut transaction)));
        assert_eq!(warning, None);
        assert_eq!(transaction.converted_fee_amount, None);
        assert_eq!(transaction.converted_fee_currency, None);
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
    fn reports_value_progress_without_network() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        settings_repository::save_default_fiat_currency(&database, "USD").unwrap(); // allow-unwrap: test setup.
        let timestamp = civil_time::epoch_seconds(2026, 3, 25, 12, 0, 0);
        let date = civil_time::format_date(timestamp);
        rate_repository::upsert_rate(&database, "EUR", "USD", &date, 1.1, 0).unwrap(); // allow-unwrap: test setup.
        let (reporter, seen) = collecting_reporter();
        let service = ExchangeFiatService::connect(database).with_progress(reporter);
        let values = [
            FiatValue {
                timestamp,
                amount: 10.0,
                currency: "USD".into(),
            },
            FiatValue {
                timestamp,
                amount: 10.0,
                currency: "EUR".into(),
            },
            FiatValue {
                timestamp,
                amount: 10.0,
                currency: " ".into(),
            },
        ];
        let (converted, warning) = block_on(service.convert_values("USD", &values));
        assert_eq!(warning, None);
        assert_eq!(converted.len(), 3);
        assert!((converted[0].unwrap() - 10.0).abs() < 1e-9); // allow-unwrap: test setup.
        assert!((converted[1].unwrap() - 11.0).abs() < 1e-9); // allow-unwrap: test setup.
        assert_eq!(converted[2], None);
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
    fn reports_chunk_progress_for_rate_ranges() {
        let chunks = rate_range_chunks("2020-01-01", "2022-06-01").unwrap(); // allow-unwrap: test setup.
        assert_eq!(chunks.len(), 3);
        assert_eq!(
            rate_range_chunks("2020-01-01", "2020-01-02").unwrap().len(), // allow-unwrap: test setup.
            1
        );
        assert!(rate_range_chunks("not-a-date", "2020-01-01").is_err());
        let (reporter, seen) = collecting_reporter();
        let mut stored = 0usize;
        let result = block_on(fetch_rate_ranges_with(
            &reporter,
            &chunks,
            |_start, _end| async {
                Ok::<_, String>(vec![(
                    "EUR".to_string(),
                    "USD".to_string(),
                    "2020-01-01".to_string(),
                    1.0,
                )])
            },
            |rates| {
                stored += rates.len();
                Ok(())
            },
        ));
        assert_eq!(result, Ok(()));
        assert_eq!(stored, 3);
        use crate::domain::ProgressUpdate;
        assert_eq!(
            collected(&seen),
            vec![
                ProgressUpdate::determinate(0, 3),
                ProgressUpdate::indeterminate(),
                ProgressUpdate::determinate(1, 3),
                ProgressUpdate::indeterminate(),
                ProgressUpdate::determinate(2, 3),
                ProgressUpdate::indeterminate(),
                ProgressUpdate::determinate(3, 3),
            ]
        );
    }
    #[test]
    fn reports_pair_progress_for_missing_rates() {
        let pairs = vec![
            ("EUR".to_string(), "2026-01-02".to_string()),
            ("GBP".to_string(), "2026-01-03".to_string()),
        ];
        let (reporter, seen) = collecting_reporter();
        let outcomes = block_on(fetch_missing_pairs_with(&reporter, &pairs, |base, date| {
            let base = base.to_string();
            let date = date.to_string();
            async move {
                let rate = if base == "EUR" { 1.1 } else { 1.2 };
                Ok::<_, String>(Some((date, rate)))
            }
        }));
        assert_eq!(outcomes.len(), 2);
        assert_eq!(outcomes[0].1, Ok(Some(("2026-01-02".to_string(), 1.1))));
        assert_eq!(outcomes[1].1, Ok(Some(("2026-01-03".to_string(), 1.2))));
        use crate::domain::ProgressUpdate;
        assert_eq!(
            collected(&seen),
            vec![
                ProgressUpdate::determinate(0, 2),
                ProgressUpdate::indeterminate(),
                ProgressUpdate::determinate(1, 2),
                ProgressUpdate::indeterminate(),
                ProgressUpdate::determinate(2, 2),
            ]
        );
    }
    #[test]
    fn reports_transaction_apply_progress() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        settings_repository::save_default_fiat_currency(&database, "USD").unwrap(); // allow-unwrap: test setup.
        let timestamp = civil_time::epoch_seconds(2026, 3, 25, 12, 0, 0);
        let date = civil_time::format_date(timestamp);
        rate_repository::upsert_rate(&database, "EUR", "USD", &date, 1.1, 0).unwrap(); // allow-unwrap: test setup.
        let (reporter, seen) = collecting_reporter();
        let service = ExchangeFiatService::connect(database).with_progress(reporter);
        let mut transaction =
            transaction(timestamp, Some(100.0), Some("EUR"), Some(2.0), Some("EUR"));
        let warning =
            block_on(service.convert_transactions(std::slice::from_mut(&mut transaction)));
        assert_eq!(warning, None);
        use crate::domain::ProgressUpdate;
        let updates = collected(&seen);
        assert_eq!(updates.last(), Some(&ProgressUpdate::determinate(2, 2)));
        assert!(updates.contains(&ProgressUpdate::determinate(1, 2)));
    }
}
