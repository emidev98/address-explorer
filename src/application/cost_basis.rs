//! Addresses cost-basis service: converts persisted USD lots into the display
//! currency and feeds them into the pure domain calculator.
use crate::application::exchange_fiat::{ExchangeFiatService, FiatValue};
use crate::application::ProgressReporter;
use crate::data::repositories::cost_basis as cost_basis_repository;
use crate::data::repositories::cost_basis::CostBasisScope;
use crate::data::{Database, DatabaseError};
use crate::domain::cost_basis::{
    summarize_buckets, AddressCostBasis, AddressCostBasisQuery, CostBasisLot, CostBasisWarning,
    CostProvider,
};
use crate::domain::price::{normalize_symbol, USD_SYMBOL};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
#[derive(Debug, thiserror::Error)]
pub enum AddressCostBasisServiceError {
    #[error("{0}")]
    Validation(String),
    #[error("database access failed: {0}")]
    Database(#[from] DatabaseError),
}
#[derive(Clone)]
pub struct AddressCostBasisService {
    database: Database,
    progress: ProgressReporter,
}
impl AddressCostBasisService {
    pub fn connect(database: Database) -> Self {
        Self {
            database,
            progress: ProgressReporter::none(),
        }
    }
    pub(crate) fn with_progress(mut self, progress: ProgressReporter) -> Self {
        self.progress = progress;
        self
    }
    /// Compute the unrealized gain/loss inputs of the requested scope in the
    /// requested display currency.
    pub async fn cost_basis(
        &self,
        query: &AddressCostBasisQuery,
    ) -> Result<AddressCostBasis, AddressCostBasisServiceError> {
        let currency = if query.currency.trim().is_empty() {
            USD_SYMBOL.to_string()
        } else {
            normalize_symbol(&query.currency)
                .map_err(|error| AddressCostBasisServiceError::Validation(error.to_string()))?
        };
        let rows = cost_basis_repository::load_lots(&self.database, query)?;
        let balances = cost_basis_repository::load_balances(&self.database, query.scope)?;
        let approximate_links =
            cost_basis_repository::count_approximate_links(&self.database, query.scope)?;
        let mut converted: Vec<Option<f64>> = vec![None; rows.len()];
        let total_rows = rows.len() as u64;
        if total_rows > 0 {
            self.progress.determinate(0, total_rows);
        }
        if currency == USD_SYMBOL {
            for (index, row) in rows.iter().enumerate() {
                converted[index] = row
                    .basis_usd
                    .filter(|basis| basis.is_finite() && *basis > 0.0);
            }
        } else {
            let mut indices = Vec::new();
            let mut values = Vec::new();
            for (index, row) in rows.iter().enumerate() {
                if let Some(basis) = row
                    .basis_usd
                    .filter(|basis| basis.is_finite() && *basis > 0.0)
                {
                    indices.push(index);
                    values.push(FiatValue {
                        timestamp: row.source_timestamp,
                        amount: basis,
                        currency: USD_SYMBOL.to_string(),
                    });
                }
            }
            if !values.is_empty() {
                let fiat = ExchangeFiatService::connect(self.database.clone())
                    .with_progress(self.progress.clone());
                let (results, _warning) = fiat.convert_values(&currency, &values).await;
                for (index, result) in indices.into_iter().zip(results) {
                    converted[index] = result.filter(|basis| basis.is_finite() && *basis > 0.0);
                }
            }
        }
        if total_rows > 0 {
            self.progress.determinate(total_rows, total_rows);
        }
        let mut missing_price_sats: i64 = 0;
        for (index, row) in rows.iter().enumerate() {
            if converted[index].is_none() {
                missing_price_sats = missing_price_sats.saturating_add(row.sats.saturating_abs());
            }
        }
        let mut wallet_lots: BTreeMap<String, Vec<CostBasisLot>> = BTreeMap::new();
        let mut provider_lots: BTreeMap<i64, VecDeque<CostBasisLot>> = BTreeMap::new();
        for (index, row) in rows.iter().enumerate() {
            let lot = CostBasisLot {
                sats: row.sats,
                basis: converted[index],
            };
            match row.scope {
                CostBasisScope::Wallet => {
                    wallet_lots
                        .entry(row.owner_key.clone())
                        .or_default()
                        .push(lot);
                }
                CostBasisScope::Exchange => {
                    if let Ok(provider_id) = row.owner_key.parse::<i64>() {
                        provider_lots.entry(provider_id).or_default().push_back(lot);
                    }
                }
                CostBasisScope::Withdrawal => {}
            }
        }
        let providers: Vec<CostProvider> = provider_lots
            .into_iter()
            .map(|(provider_id, lots)| CostProvider { provider_id, lots })
            .collect();
        let mut wallet_balances: BTreeMap<String, i64> = BTreeMap::new();
        let mut provider_balances: BTreeMap<i64, i64> = BTreeMap::new();
        let mut rate_limited_count: i64 = 0;
        let mut holdings_sats: i64 = 0;
        for balance in &balances {
            if balance.tx_index_rate_limited {
                rate_limited_count = rate_limited_count.saturating_add(1);
            }
            holdings_sats = holdings_sats.saturating_add(balance.balance_sats);
            if let Some(exchange_id) = balance.exchange_id {
                let entry = provider_balances.entry(exchange_id).or_default();
                *entry = entry.saturating_add(balance.balance_sats);
            } else {
                let entry = wallet_balances.entry(balance.address.clone()).or_default();
                *entry = entry.saturating_add(balance.balance_sats);
            }
        }
        let mut buckets: Vec<(Vec<CostBasisLot>, i64)> = Vec::new();
        for (address, balance_sats) in wallet_balances {
            let lots = wallet_lots.remove(&address).unwrap_or_default();
            buckets.push((lots, balance_sats));
        }
        let mut provider_ids_with_lots: BTreeSet<i64> = BTreeSet::new();
        for provider in providers {
            provider_ids_with_lots.insert(provider.provider_id);
            let balance_sats = provider_balances
                .get(&provider.provider_id)
                .copied()
                .unwrap_or(0);
            buckets.push((provider.lots.into_iter().collect(), balance_sats));
        }
        for (provider_id, balance_sats) in provider_balances {
            if !provider_ids_with_lots.contains(&provider_id) {
                buckets.push((Vec::new(), balance_sats));
            }
        }
        let mut warnings = Vec::new();
        if rate_limited_count > 0 {
            warnings.push(CostBasisWarning::RateLimited {
                count: rate_limited_count,
            });
        }
        if approximate_links > 0 {
            warnings.push(CostBasisWarning::ApproximateLink {
                count: approximate_links,
            });
        }
        if missing_price_sats > 0 {
            warnings.push(CostBasisWarning::MissingPrice {
                sats: missing_price_sats,
            });
        }
        Ok(summarize_buckets(
            currency,
            holdings_sats,
            &buckets,
            warnings,
        ))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::repositories::addresses as address_repository;
    use crate::data::repositories::exchanges as exchange_repository;
    use crate::data::repositories::fiat_rates as rate_repository;
    use crate::data::repositories::prices as price_repository;
    use crate::domain::address::{AddressScopeFilter, StoredAddress};
    use crate::domain::exchange::{ExchangeTxType, MatchState, OnChainLink, OnChainLinkSource};
    use crate::domain::price::Price;
    use rusqlite::{params, OptionalExtension};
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
    fn insert_lot(
        database: &Database,
        scope: &str,
        owner_key: &str,
        sats: i64,
        basis_usd: Option<f64>,
        source_kind: &str,
        source_timestamp: i64,
    ) {
        assert_eq!(source_kind, "price");
        let connection = database.connection().unwrap(); // allow-unwrap: test setup.
        if let Some(basis) = basis_usd {
            connection
                .execute(
                    "INSERT INTO historical_prices (close_time, close, symbol)
                     VALUES (?1, ?2, 'USD')
                     ON CONFLICT(symbol, close_time) DO UPDATE SET close = excluded.close",
                    params![source_timestamp, basis],
                )
                .unwrap(); // allow-unwrap: test setup.
        }
        match scope {
            "wallet" => {
                connection
                    .execute(
                        "INSERT INTO transactions (
                            address, txid, version, locktime, size, weight, fee,
                            confirmed, block_time
                         ) VALUES (?1, lower(hex(randomblob(16))), 2, 0, 100, 400, 1000, 1, ?2)",
                        params![owner_key, source_timestamp],
                    )
                    .unwrap(); // allow-unwrap: test setup.
                let transaction_id = connection.last_insert_rowid();
                connection
                    .execute(
                        "INSERT INTO transaction_outputs (
                            transaction_id, output_index, scriptpubkey, scriptpubkey_asm,
                            scriptpubkey_type, scriptpubkey_address, value
                         ) VALUES (?1, 0, '0014abcd', 'asm', 'v0_p2wpkh', ?2, ?3)",
                        params![transaction_id, owner_key, sats],
                    )
                    .unwrap(); // allow-unwrap: test setup.
            }
            "exchange" => {
                let provider_id: i64 = owner_key.parse().unwrap(); // allow-unwrap: test setup.
                let exchange_id: i64 = connection
                    .query_row(
                        "SELECT id FROM exchange_accounts
                         WHERE provider_id = ?1 ORDER BY id LIMIT 1",
                        [provider_id],
                        |row| row.get(0),
                    )
                    .optional()
                    .unwrap() // allow-unwrap: test setup.
                    .unwrap_or_else(|| {
                        connection
                            .execute(
                                "INSERT INTO exchange_accounts (
                                    name, provider_id, created_at, last_modified_at
                                 ) VALUES ('Test', ?1, 1, 1)",
                                [provider_id],
                            )
                            .unwrap(); // allow-unwrap: test setup.
                        connection.last_insert_rowid()
                    });
                connection
                    .execute(
                        "INSERT INTO exchange_transactions (
                            exchange_id, fingerprint, timestamp, tx_type, amount_sats,
                            currency, raw_data, match_state, created_at, updated_at
                         ) VALUES (?1, ?2, ?3, 'buy', ?4, 'BTC', '{}', 'unmatched', 1, 1)",
                        params![
                            exchange_id,
                            format!("lot-{source_timestamp}-{sats}"),
                            source_timestamp,
                            sats
                        ],
                    )
                    .unwrap(); // allow-unwrap: test setup.
            }
            other => panic!("unsupported test lot scope {other}"),
        }
    }
    #[test]
    fn mixed_wallet_and_provider_holdings_sum_exactly() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qwallet".into(),
                wallet_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qexchange".into(),
                exchange_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute_batch(
                "UPDATE addresses SET chain_funded_txo_sum = 100000000, chain_spent_txo_sum = 0
                 WHERE address = 'bc1qwallet';
                 UPDATE addresses SET exchange_balance_sats = 50000000
                 WHERE address = 'bc1qexchange';
                 INSERT INTO exchanges_types (id, name, slug) VALUES (99, 'Test provider', 'test-provider');",
            )
            .unwrap(); // allow-unwrap: test setup.
                       // Set the provider account on the existing seeded provider id instead of
                       // inserting a new one; the address references provider 1.
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute(
                "UPDATE addresses SET exchange_id = 1 WHERE address = 'bc1qexchange'",
                [],
            )
            .unwrap(); // allow-unwrap: test setup.
        insert_lot(
            &database,
            "wallet",
            "bc1qwallet",
            100_000_000,
            Some(10.0),
            "price",
            1_000,
        );
        insert_lot(
            &database,
            "exchange",
            "1",
            50_000_000,
            Some(20.0),
            "price",
            2_000,
        );
        let service = AddressCostBasisService::connect(database);
        let result = block_on(service.cost_basis(&AddressCostBasisQuery {
            scope: AddressScopeFilter::All,
            currency: "USD".into(),
        }))
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(result.currency, "USD");
        assert_eq!(result.holdings_sats, 150_000_000);
        assert_eq!(result.priced_sats, 150_000_000);
        assert_eq!(result.unpriced_sats, 0);
        assert!((result.cost_basis - 20.0).abs() < 1e-9);
        assert_eq!(result.coverage_percent, Some(100.0));
        assert!(result.warnings.is_empty());
    }
    #[test]
    fn non_usd_target_converts_basis_through_cached_rates() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qwallet".into(),
                wallet_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute(
                "UPDATE addresses SET chain_funded_txo_sum = 100000000
                 WHERE address = 'bc1qwallet'",
                [],
            )
            .unwrap(); // allow-unwrap: test setup.
        let timestamp = 1_700_000_000;
        let date = crate::domain::civil_time::format_date(timestamp);
        rate_repository::upsert_rate(&database, "USD", "EUR", &date, 0.9, 0).unwrap(); // allow-unwrap: test setup.
        insert_lot(
            &database,
            "wallet",
            "bc1qwallet",
            100_000_000,
            Some(10.0),
            "price",
            timestamp,
        );
        let service = AddressCostBasisService::connect(database);
        let result = block_on(service.cost_basis(&AddressCostBasisQuery {
            scope: AddressScopeFilter::Wallets,
            currency: "eur".into(),
        }))
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(result.currency, "EUR");
        assert!((result.cost_basis - 9.0).abs() < 1e-9);
    }
    #[test]
    fn missing_price_and_rate_limited_warnings_are_reported() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qwallet".into(),
                wallet_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        address_repository::set_tx_index_rate_limited(&database, "bc1qwallet", true).unwrap(); // allow-unwrap: test setup.
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute(
                "UPDATE addresses SET chain_funded_txo_sum = 100000000
                 WHERE address = 'bc1qwallet'",
                [],
            )
            .unwrap(); // allow-unwrap: test setup.
        insert_lot(
            &database,
            "wallet",
            "bc1qwallet",
            100_000_000,
            None,
            "price",
            1_000,
        );
        let service = AddressCostBasisService::connect(database);
        let result = block_on(service.cost_basis(&AddressCostBasisQuery {
            scope: AddressScopeFilter::Wallets,
            currency: "USD".into(),
        }))
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(result.unpriced_sats, 100_000_000);
        assert_eq!(result.cost_basis, 0.0);
        assert_eq!(result.coverage_percent, Some(0.0));
        assert_eq!(
            result.warnings,
            vec![
                CostBasisWarning::RateLimited { count: 1 },
                CostBasisWarning::MissingPrice { sats: 100_000_000 },
            ]
        );
    }
    #[test]
    fn balance_without_matching_transactions_reports_a_mismatch_warning() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qwallet".into(),
                wallet_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute(
                "UPDATE addresses SET chain_funded_txo_sum = 100000000
                 WHERE address = 'bc1qwallet'",
                [],
            )
            .unwrap(); // allow-unwrap: test setup.
        insert_lot(
            &database,
            "wallet",
            "bc1qwallet",
            90_000_000,
            Some(10.0),
            "price",
            1_000,
        );
        let service = AddressCostBasisService::connect(database);
        let result = block_on(service.cost_basis(&AddressCostBasisQuery {
            scope: AddressScopeFilter::Wallets,
            currency: "USD".into(),
        }))
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(result.priced_sats, 90_000_000);
        assert_eq!(result.unpriced_sats, 10_000_000);
        assert!((result.cost_basis - 9.0).abs() < 1e-9);
        assert_eq!(result.coverage_percent, Some(90.0));
        assert_eq!(
            result.warnings,
            vec![CostBasisWarning::BalanceMismatch { sats: 10_000_000 }]
        );
    }
    #[test]
    fn newest_price_does_not_change_holdings_cost_basis() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qwallet".into(),
                wallet_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute(
                "UPDATE addresses SET chain_funded_txo_sum = 100000000
                 WHERE address = 'bc1qwallet'",
                [],
            )
            .unwrap(); // allow-unwrap: test setup.
        insert_lot(
            &database,
            "wallet",
            "bc1qwallet",
            100_000_000,
            Some(10.0),
            "price",
            1_000,
        );
        price_repository::store_price(
            &database,
            &Price {
                symbol: "USD".into(),
                close_time: 2_000,
                close: 20.0,
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let service = AddressCostBasisService::connect(database.clone());
        let query = AddressCostBasisQuery {
            scope: AddressScopeFilter::Wallets,
            currency: "USD".into(),
        };
        let first = block_on(service.cost_basis(&query)).unwrap(); // allow-unwrap: test setup.
        price_repository::store_price(
            &database,
            &Price {
                symbol: "USD".into(),
                close_time: 3_000,
                close: 60_000.0,
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        let second = block_on(service.cost_basis(&query)).unwrap(); // allow-unwrap: test setup.
        assert_eq!(first.cost_basis, second.cost_basis);
        assert_eq!(first.holdings_sats, second.holdings_sats);
    }
    #[test]
    fn empty_selection_returns_zeroes_without_warnings() {
        let service = AddressCostBasisService::connect(Database::open_in_memory().unwrap()); // allow-unwrap: test setup.
        let result = block_on(service.cost_basis(&AddressCostBasisQuery {
            scope: AddressScopeFilter::All,
            currency: "USD".into(),
        }))
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(result.holdings_sats, 0);
        assert_eq!(result.priced_sats, 0);
        assert_eq!(result.unpriced_sats, 0);
        assert_eq!(result.cost_basis, 0.0);
        assert_eq!(result.coverage_percent, None);
        assert!(result.warnings.is_empty());
    }
    #[test]
    fn invalid_currency_is_a_validation_error() {
        let service = AddressCostBasisService::connect(Database::open_in_memory().unwrap()); // allow-unwrap: test setup.
        let result = block_on(service.cost_basis(&AddressCostBasisQuery {
            scope: AddressScopeFilter::All,
            currency: "u$d".into(),
        }));
        assert!(matches!(
            result,
            Err(AddressCostBasisServiceError::Validation(_))
        ));
    }
    #[test]
    fn scopes_filter_wallets_unassigned_and_exchange_providers() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qwallet".into(),
                wallet_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qunassigned".into(),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qexch".into(),
                exchange_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap(); // allow-unwrap: test setup.
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute_batch(
                "UPDATE addresses SET chain_funded_txo_sum = 100000000
                     WHERE address = 'bc1qwallet';
                 UPDATE addresses SET chain_funded_txo_sum = 50000000
                     WHERE address = 'bc1qunassigned';
                 UPDATE addresses SET exchange_balance_sats = 25000000
                     WHERE address = 'bc1qexch';",
            )
            .unwrap(); // allow-unwrap: test setup.
        insert_lot(
            &database,
            "wallet",
            "bc1qwallet",
            100_000_000,
            Some(10.0),
            "price",
            1_000,
        );
        insert_lot(
            &database,
            "wallet",
            "bc1qunassigned",
            50_000_000,
            Some(20.0),
            "price",
            1_100,
        );
        insert_lot(
            &database,
            "exchange",
            "1",
            25_000_000,
            Some(30.0),
            "price",
            1_200,
        );
        let service = AddressCostBasisService::connect(database);
        let run = |scope| {
            block_on(service.cost_basis(&AddressCostBasisQuery {
                scope,
                currency: "USD".into(),
            }))
            .unwrap() // allow-unwrap: test setup.
        };
        let wallets = run(AddressScopeFilter::Wallets);
        assert_eq!(wallets.holdings_sats, 100_000_000);
        assert_eq!(wallets.cost_basis, 10.0);
        let exchanges = run(AddressScopeFilter::Exchanges);
        assert_eq!(exchanges.holdings_sats, 25_000_000);
        assert_eq!(exchanges.cost_basis, 7.5);
        let all = run(AddressScopeFilter::All);
        assert_eq!(all.holdings_sats, 175_000_000);
        assert_eq!(all.cost_basis, 27.5);
        assert_eq!(all.coverage_percent, Some(100.0));
        assert!(all.warnings.is_empty());
    }
    #[test]
    fn provider_fifo_pools_accounts_and_reports_an_approximate_link_warning() {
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
        let first_account =
            exchange_repository::create_account(&database, "First", Some(1)).unwrap(); // allow-unwrap: test setup.
        let second_account =
            exchange_repository::create_account(&database, "Second", Some(1)).unwrap(); // allow-unwrap: test setup.
        let write = |timestamp: i64,
                     tx_type: ExchangeTxType,
                     amount_sats: i64,
                     fiat: Option<f64>,
                     match_state: MatchState,
                     link: Option<OnChainLink>| {
            exchange_repository::ExchangeTransactionWrite {
                fingerprint: format!("{timestamp}-{}-{amount_sats}", tx_type.as_str()),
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
                match_state,
                matched_tx_id: None,
                on_chain_link: link,
                is_manually_edited: false,
                is_intentional_duplicate: false,
            }
        };
        exchange_repository::insert_imported_transactions(
            &database,
            first_account.id,
            &[write(
                1_000,
                ExchangeTxType::Buy,
                50_000_000,
                Some(10_000.0),
                MatchState::Unmatched,
                None,
            )],
            1_000,
        )
        .unwrap(); // allow-unwrap: test setup.
        exchange_repository::insert_imported_transactions(
            &database,
            second_account.id,
            &[write(
                2_000,
                ExchangeTxType::Buy,
                100_000_000,
                Some(30_000.0),
                MatchState::Unmatched,
                None,
            )],
            2_000,
        )
        .unwrap(); // allow-unwrap: test setup.
        exchange_repository::insert_imported_transactions(
            &database,
            first_account.id,
            &[write(
                3_000,
                ExchangeTxType::Sell,
                100_000_000,
                None,
                MatchState::Unmatched,
                None,
            )],
            3_000,
        )
        .unwrap(); // allow-unwrap: test setup.
        let service = AddressCostBasisService::connect(database.clone());
        let query = AddressCostBasisQuery {
            scope: AddressScopeFilter::Exchanges,
            currency: "USD".into(),
        };
        let result = block_on(service.cost_basis(&query)).unwrap(); // allow-unwrap: test setup.
        assert_eq!(result.holdings_sats, 50_000_000);
        assert_eq!(result.priced_sats, 50_000_000);
        assert_eq!(result.unpriced_sats, 0);
        assert_eq!(result.cost_basis, 15_000.0);
        assert_eq!(result.coverage_percent, Some(100.0));
        assert!(result.warnings.is_empty());
        exchange_repository::insert_imported_transactions(
            &database,
            second_account.id,
            &[write(
                4_000,
                ExchangeTxType::Withdrawal,
                25_000_000,
                None,
                MatchState::AmountDateMatch,
                Some(OnChainLink {
                    txid: "tx-approx".into(),
                    local_addresses: Vec::new(),
                    source: OnChainLinkSource::AmountDate,
                    linked_at: 4_000,
                }),
            )],
            4_000,
        )
        .unwrap(); // allow-unwrap: test setup.
        let result = block_on(service.cost_basis(&query)).unwrap(); // allow-unwrap: test setup.
        assert_eq!(result.holdings_sats, 25_000_000);
        assert_eq!(result.cost_basis, 7_500.0);
        assert_eq!(
            result.warnings,
            vec![CostBasisWarning::ApproximateLink { count: 1 }]
        );
    }
}
