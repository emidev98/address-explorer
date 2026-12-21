//! Data migrations that bulk-load reference datasets into SQLite.
//!
//! The packed BTC price history in `assets/pricing/btc_usd.bin` becomes the
//! `USD` rows of `historical_prices` through the `0015_historical_prices_data`
//! entry. The file layout is specified by `assets/pricing/README.md` and
//! decoded by [`pricing_format`]; the import rules are:
//!
//! - records that do not decode are skipped by the codec;
//! - duplicate close times keep the first occurrence in file order, enforced
//!   with `INSERT OR IGNORE`, which also makes a re-run of the import a no-op.
//!
//! The researched catalog in `migrations/0019_addresses_data.sql` becomes the
//! exchange-scoped rows of the `addresses` table through the
//! `0019_addresses_data` entry. Conflicts on the address primary key are
//! ignored so an existing address keeps the user's description and
//! classification.
//!
//! Seed migrations run for persistent databases: native on-disk databases
//! (`open_path`, `open_default`) and the browser-local database opened by the
//! web worker. In-memory test databases skip them; see `run_migrations` in
//! `migrations.rs`.
use super::pricing_format;
use super::DatabaseError;
use crate::data::repositories::exchanges as exchange_repository;
use rusqlite::{params, Connection};
use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use std::fs;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
#[cfg(target_arch = "wasm32")]
use std::sync::{LazyLock, Mutex};
/// Quote symbol of the imported price history.
pub const BTC_USD_SYMBOL: &str = "USD";
#[cfg(not(target_arch = "wasm32"))]
const PACKED_ENV_VAR: &str = "ADDRESS_EXPLORER_PRICING_FILE";
/// Native builds carry the pack, because an installed binary has no build
/// checkout or asset directory to read it from. The environment variable still
/// overrides it at runtime.
#[cfg(not(target_arch = "wasm32"))]
const PACKED_PRICING_BYTES: &[u8] = include_bytes!("../../assets/pricing/btc_usd.bin");
/// Researched exchange-wallet catalog imported by the `0019_addresses_data`
/// seed migration. Every row is tagged by exchange name and existing addresses
/// keep their user-edited description and owner.
const EXCHANGE_ADDRESS_CATALOG_SQL: &str = include_str!("migrations/0019_addresses_data.sql",);
/// Number of exchange wallets the catalog is expected to cover. Keep in sync
/// with the SQL file; the seed fails loudly when a catalog name is missing.
const EXCHANGE_ADDRESS_CATALOG_SIZE: i64 = 296;

/// Packed price text supplied by the browser worker. The PWA precaches the
/// 6.2 MB asset and fetches it before opening a new local database, so the
/// WASM seed never touches `std::fs`.
#[cfg(target_arch = "wasm32")]
static PACKED_PRICING_TEXT: LazyLock<Mutex<Option<String>>> = LazyLock::new(|| Mutex::new(None));

/// Install the packed pricing text fetched by the browser worker.
#[cfg(target_arch = "wasm32")]
pub fn set_packed_pricing_text(text: String) {
    *PACKED_PRICING_TEXT
        .lock()
        .expect("packed pricing text lock poisoned") = Some(text);
}
/// Data migration `0015_historical_prices_data` entry point.
///
/// Fails loudly when the packed pricing file cannot be located or yields no
/// importable rows, because a migration MUST NOT silently produce an empty
/// reference table.
pub fn historical_prices(
    connection: &Connection,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), DatabaseError> {
    #[cfg(not(target_arch = "wasm32"))]
    let imported = {
        let override_value = std::env::var(PACKED_ENV_VAR).ok();
        import_native_packed_prices(connection, override_value.as_deref(), progress)?
    };
    #[cfg(target_arch = "wasm32")]
    let imported = {
        let text = PACKED_PRICING_TEXT
            .lock()
            .expect("packed pricing text lock poisoned")
            .clone()
            .ok_or_else(|| {
                DatabaseError::new(
                    "the browser worker did not provide the packed pricing asset before opening the database",
                )
            })?;
        import_packed_prices_text(connection, &text, progress)?
    };
    if imported == 0 {
        return Err(DatabaseError::new(
            "historical price import produced no rows",
        ));
    }
    Ok(())
}
/// Import the packed price history from the override file when one is
/// configured, otherwise from the copy embedded at build time.
#[cfg(not(target_arch = "wasm32"))]
fn import_native_packed_prices(
    connection: &Connection,
    override_value: Option<&str>,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<usize, DatabaseError> {
    if let Some(path) = packed_pricing_override(override_value)? {
        return import_packed_prices(connection, &path, progress);
    }
    let contents = std::str::from_utf8(PACKED_PRICING_BYTES).map_err(|error| {
        DatabaseError::new(format!(
            "the embedded packed pricing file is not valid UTF-8: {error}"
        ))
    })?;
    import_packed_prices_text(connection, contents, progress)
}
/// Validate the `ADDRESS_EXPLORER_PRICING_FILE` value. An explicitly set but
/// unusable path is an error instead of a silent fallback, so a typo cannot
/// seed the wrong reference data unnoticed.
#[cfg(not(target_arch = "wasm32"))]
fn packed_pricing_override(value: Option<&str>) -> Result<Option<PathBuf>, DatabaseError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.trim().is_empty() {
        return Err(DatabaseError::new(format!(
            "{PACKED_ENV_VAR} is set but empty"
        )));
    }
    let path = PathBuf::from(value);
    if path.is_file() {
        return Ok(Some(path));
    }
    Err(DatabaseError::new(format!(
        "{PACKED_ENV_VAR} points at a missing file: {}",
        path.display()
    )))
}
/// Parse the packed pricing file at `path` and insert one row per decoded
/// record into `historical_prices`. Returns the number of rows attempted
/// (including rows rejected by the primary key, which keeps the first
/// occurrence).
#[cfg(not(target_arch = "wasm32"))]
pub fn import_packed_prices(
    connection: &Connection,
    path: &Path,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<usize, DatabaseError> {
    let contents = fs::read_to_string(path).map_err(DatabaseError::from)?;
    import_packed_prices_text(connection, &contents, progress)
}

/// Parse packed pricing text and insert one row per decoded record.
///
/// Shared by the native file reader and the browser worker's precached asset.
pub fn import_packed_prices_text(
    connection: &Connection,
    contents: &str,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<usize, DatabaseError> {
    let records = pricing_format::parse_records(contents);
    let total = records.len() as u64;
    progress(0, Some(total));
    let mut statement = connection.prepare(
        "INSERT OR IGNORE INTO historical_prices (close_time, close, symbol)
         VALUES (?1, ?2, ?3)",
    )?;
    let mut imported = 0usize;
    for record in &records {
        statement.execute(params![
            record.close_time,
            record.close_cents as f64 / 100.0,
            BTC_USD_SYMBOL
        ])?;
        imported += 1;
        progress(imported as u64, Some(total));
    }
    Ok(imported)
}
/// Data migration `0019_addresses_data` entry point.
///
/// Imports the researched catalog. The migration is idempotent and never
/// overwrites a user-edited description or classification.
pub fn addresses(
    connection: &Connection,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), DatabaseError> {
    exchange_address_catalog(connection, progress)
}
/// Imports the researched exchange-wallet catalog from
/// `migrations/0019_addresses_data.sql`.
///
/// The SQL is idempotent: it joins the exchange catalog by name and skips
/// addresses that are already stored, so user-edited descriptions and
/// classifications are preserved.
pub fn exchange_address_catalog(
    connection: &Connection,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), DatabaseError> {
    progress(0, None);
    connection.execute_batch(EXCHANGE_ADDRESS_CATALOG_SQL)?;
    let stored: i64 = connection.query_row(
        "SELECT COUNT(*) FROM addresses WHERE exchange_id IS NOT NULL",
        [],
        |row| row.get(0),
    )?;
    if stored < EXCHANGE_ADDRESS_CATALOG_SIZE {
        return Err(
            DatabaseError::new(
                format!(
                    "exchange address catalog stored {stored} rows, expected at least {EXCHANGE_ADDRESS_CATALOG_SIZE}",
                ),
            ),
        );
    }
    let exchange_ids = exchange_type_ids(connection)?;
    for id in exchange_ids.values() {
        exchange_repository::refresh_provider_balance(connection, *id)?;
    }
    let total = EXCHANGE_ADDRESS_CATALOG_SIZE as u64;
    progress(total, Some(total));
    Ok(())
}
/// Map of the exchange catalog names to their `exchanges_types` ids.
fn exchange_type_ids(connection: &Connection) -> Result<BTreeMap<String, i64>, DatabaseError> {
    let mut statement = connection.prepare("SELECT id, name FROM exchanges_types")?;
    let rows = statement.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get(1)?)))?;
    let mut ids = BTreeMap::new();
    for row in rows {
        let (id, name) = row?;
        ids.insert(name, id);
    }
    Ok(ids)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::migrations;
    use crate::data::Database;
    use crate::domain::address::validate_bitcoin_address;
    use crate::domain::civil_time::epoch_seconds;
    use std::sync::atomic::{AtomicU64, Ordering};
    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);
    struct TempPricingFile(PathBuf);
    impl TempPricingFile {
        fn write(contents: &str) -> Self {
            let counter = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "address-explorer-seed-test-{}-{counter}.bin",
                std::process::id(),
            ));
            fs::write(&path, contents).unwrap();
            Self(path)
        }
    }
    impl Drop for TempPricingFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }
    fn fresh_connection() -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        let schema = migrations::schema_sql("historical_prices")
            .expect("historical_prices must stay a SQL migration");
        connection.execute_batch(schema).unwrap();
        connection
    }
    #[test]
    fn import_writes_close_time_close_and_usd_symbol() {
        let packed = TempPricingFile::write("201801010014591355615,");
        let connection = fresh_connection();
        assert_eq!(
            import_packed_prices(&connection, &packed.0, &mut |_, _| {}).unwrap(), // allow-unwrap: test setup.
            1
        );
        let (close_time, close, symbol): (i64, f64, String) = connection
            .query_row(
                "SELECT close_time, close, symbol FROM historical_prices",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(close_time, epoch_seconds(2018, 1, 1, 0, 14, 59));
        assert_eq!(close, 13556.15);
        assert_eq!(symbol, BTC_USD_SYMBOL);
    }
    #[test]
    fn packed_price_progress_counts_parsed_records() {
        let connection = fresh_connection();
        let mut updates = Vec::new();
        let mut report = |completed: u64, total: Option<u64>| updates.push((completed, total));
        let imported = import_packed_prices_text(
            &connection,
            "201801010014591355615,201801020014591355615,",
            &mut report,
        )
        .unwrap(); // allow-unwrap: test setup.
        assert_eq!(imported, 2);
        assert_eq!(updates, vec![(0, Some(2)), (1, Some(2)), (2, Some(2))]);
    }
    #[test]
    fn import_keeps_the_first_row_of_a_duplicate_close_time() {
        let packed = TempPricingFile::write("20180707061459659290,2018070706145910811555,");
        let connection = fresh_connection();
        assert_eq!(
            import_packed_prices(&connection, &packed.0, &mut |_, _| {}).unwrap(), // allow-unwrap: test setup.
            2
        );
        let close: f64 = connection
            .query_row(
                "SELECT close FROM historical_prices WHERE symbol = 'USD'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(close, 6592.9);
    }
    #[test]
    fn import_skips_malformed_records() {
        let packed = TempPricingFile::write(
            "201801010014591355615,not-a-record,201813010014591355615,20180101001459,",
        );
        let connection = fresh_connection();
        assert_eq!(
            import_packed_prices(&connection, &packed.0, &mut |_, _| {}).unwrap(), // allow-unwrap: test setup.
            1
        );
        let count: i64 = connection
            .query_row("SELECT COUNT(*) FROM historical_prices", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 1);
    }
    #[test]
    fn import_fails_for_a_missing_file() {
        let connection = fresh_connection();
        assert!(import_packed_prices(
            &connection,
            Path::new("/nonexistent/definitely-missing.bin"),
            &mut |_, _| {},
        )
        .is_err(),);
    }
    #[test]
    fn full_migration_imports_the_embedded_pricing_file() {
        let connection = fresh_connection();
        historical_prices(&connection, &mut |_, _| {}).unwrap(); // allow-unwrap: test setup.
        let count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM historical_prices WHERE symbol = 'USD'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(count > 290_000, "unexpectedly few rows imported: {count}");
        let first: i64 = connection
            .query_row("SELECT MIN(close_time) FROM historical_prices", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(first, epoch_seconds(2013, 4, 29, 23, 59, 59));
        let close: f64 = connection
            .query_row(
                "SELECT close FROM historical_prices WHERE close_time = ?1",
                [epoch_seconds(2018, 1, 1, 0, 14, 59)],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(close, 13556.15);
    }
    #[test]
    fn embedded_pack_seeds_prices_without_an_override() -> Result<(), DatabaseError> {
        let connection = fresh_connection();
        let imported = import_native_packed_prices(&connection, None, &mut |_, _| {})?;
        assert!(
            imported > 290_000,
            "unexpectedly few rows imported: {imported}"
        );
        Ok(())
    }
    #[test]
    fn override_file_takes_precedence_over_the_embedded_pack() -> Result<(), DatabaseError> {
        let packed = TempPricingFile::write("201801010014591355615,");
        let path = packed.0.to_string_lossy().into_owned();
        let connection = fresh_connection();
        assert_eq!(
            import_native_packed_prices(&connection, Some(&path), &mut |_, _| {})?,
            1
        );
        Ok(())
    }
    #[test]
    fn unusable_override_is_rejected_instead_of_falling_back() {
        assert!(packed_pricing_override(Some("")).is_err());
        assert!(packed_pricing_override(Some("/nonexistent/definitely-missing.bin")).is_err());
        assert!(matches!(packed_pricing_override(None), Ok(None)));
    }
    #[test]
    fn exchange_address_catalog_imports_verified_wallets_idempotently() {
        let database = Database::open_in_memory().unwrap();
        let connection = database.connection().unwrap();
        exchange_address_catalog(&connection, &mut |_, _| {}).unwrap(); // allow-unwrap: test setup.
        connection
            .execute(
                "UPDATE addresses SET description = 'Wallet 1'
                 WHERE address = '34xp4vRoCGJym3xR7yCVPFHoCNxv4Twseo'",
                [],
            )
            .unwrap();
        exchange_address_catalog(&connection, &mut |_, _| {}).unwrap(); // allow-unwrap: test setup.
        exchange_address_catalog(&connection, &mut |_, _| {}).unwrap(); // allow-unwrap: test setup.
        let counts = ["Binance", "Crypto.com", "Revolut"]
            .into_iter()
            .map(|name| {
                connection
                    .query_row(
                        "SELECT COUNT(*) FROM addresses a
                         JOIN exchanges_types e ON e.id = a.exchange_id
                         WHERE e.name = ?1",
                        [name],
                        |row| row.get::<_, i64>(0),
                    )
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(counts, [70, 7, 5]);
        let total: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM addresses WHERE exchange_id IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(total, 296);
        let description: String = connection
            .query_row(
                "SELECT description FROM addresses
                 WHERE address = '34xp4vRoCGJym3xR7yCVPFHoCNxv4Twseo'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(description, "Wallet 1");
        let mut statement = connection
            .prepare(
                "SELECT address, description FROM addresses
                 WHERE exchange_id IS NOT NULL",
            )
            .unwrap();
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        for (address, description) in rows {
            assert_eq!(validate_bitcoin_address(&address).unwrap(), address);
            assert!(description
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty()),);
        }
    }
    #[test]
    fn addresses_seed_imports_the_catalog_idempotently() {
        let database = Database::open_in_memory().unwrap();
        let connection = database.connection().unwrap();
        let mut updates = Vec::new();
        let mut report = |completed: u64, total: Option<u64>| updates.push((completed, total));
        addresses(&connection, &mut report).unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            updates,
            vec![
                (0, None),
                (
                    EXCHANGE_ADDRESS_CATALOG_SIZE as u64,
                    Some(EXCHANGE_ADDRESS_CATALOG_SIZE as u64)
                )
            ]
        );
        addresses(&connection, &mut |_, _| {}).unwrap(); // allow-unwrap: test setup.
        let total: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM addresses WHERE exchange_id IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(total, EXCHANGE_ADDRESS_CATALOG_SIZE);
        let description: String = connection
            .query_row(
                "SELECT description FROM addresses
                 WHERE address = '3LYJfcfHPXYJreMsASk2jkn69LWEYKzexb'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(description, "Binance BTCB reserve");
    }
    #[test]
    fn exchange_address_catalog_moves_the_provider_balance_to_the_new_anchor() {
        let database = Database::open_in_memory().unwrap();
        let connection = database.connection().unwrap();
        connection
            .execute(
                "INSERT INTO exchange_accounts
                    (name, provider_id, created_at, last_modified_at)
                 VALUES ('binance_btc', 1, 1, 1)",
                [],
            )
            .unwrap();
        let account_id = connection.last_insert_rowid();
        connection
            .execute(
                "INSERT INTO exchange_transactions (
                    exchange_id, fingerprint, timestamp, tx_type, amount_sats,
                    currency, raw_data, match_state, created_at, updated_at
                 ) VALUES (?1, 'catalog-anchor', 1, 'buy', 100000000,
                    'BTC', '{}', 'unmatched', 1, 1)",
                [account_id],
            )
            .unwrap();
        addresses(&connection, &mut |_, _| {}).unwrap(); // allow-unwrap: test setup.
        let (address, balance): (String, i64) = connection
            .query_row(
                "SELECT address, exchange_balance_sats FROM addresses
                 WHERE exchange_id = 1 AND exchange_balance_sats <> 0",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(address, "12VuUfQHTGqWDvBzm8TBad1mZBm4hjGEzN");
        assert_eq!(balance, 100_000_000);
    }
}
