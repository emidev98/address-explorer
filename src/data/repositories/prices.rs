//! SQL access to `historical_prices`. Callers run these synchronous
//! functions away from the UI path; the guard inside `Database` keeps
//! them serialized.
use super::cost_basis as cost_basis_repository;
use crate::data::{Database, DatabaseError};
use crate::domain::price::{Price, PriceRow};
use crate::domain::table::SortDirection;
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
/// Sortable columns of the historical prices table: the fixed allowlist the
/// dynamic `ORDER BY` identifier is selected from. Client sort keys never reach SQL directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceSortColumn {
    /// Close time, API key `date`.
    CloseTime,
    /// Close price, API key `price`.
    Close,
}
impl PriceSortColumn {
    /// Parse the client-facing sort key; unknown keys are rejected by the
    /// caller at the service boundary.
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "date" => Some(Self::CloseTime),
            "price" => Some(Self::Close),
            _ => None,
        }
    }
    /// `ORDER BY` expression of the column. Dates are stored as epoch
    /// seconds and closes as `REAL`, so ordering follows the typed storage
    /// class: dates compare as dates and numbers as numbers, never as
    /// formatted strings.
    fn order_expression(self) -> &'static str {
        match self {
            Self::CloseTime => "close_time",
            Self::Close => "close",
        }
    }
}
/// The `WHERE` fragment shared by [`list_prices`] and [`count_prices`]:
/// the symbol and the optional close-time bounds.
const LIST_WHERE: &str = "symbol = ?1
       AND (?2 <= 0 OR close_time >= ?2)
       AND (?3 <= 0 OR close_time <= ?3)";
/// Look up the stored price of a symbol at an exact close time.
pub fn find_price(
    database: &Database,
    symbol: &str,
    close_time: i64,
) -> Result<Option<Price>, DatabaseError> {
    let connection = database.connection()?;
    connection
        .query_row(
            "SELECT close_time, close, symbol FROM historical_prices
             WHERE symbol = ?1 AND close_time = ?2",
            params![symbol, close_time],
            |row| {
                Ok(Price {
                    close_time: row.get(0)?,
                    close: row.get(1)?,
                    symbol: row.get(2)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
}
/// Newest stored close of `symbol` within the inclusive `[from_time,
/// to_time]` window.
///
/// Price resolution uses it after the imported 15-minute coverage to prefer a
/// recent intraday close over the daily one, without changing the daily-close
/// semantics outside the granular window.
pub fn find_latest_price_between(
    database: &Database,
    symbol: &str,
    from_time: i64,
    to_time: i64,
) -> Result<Option<Price>, DatabaseError> {
    if from_time > to_time {
        return Ok(None);
    }
    let connection = database.connection()?;
    connection
        .query_row(
            "SELECT close_time, close, symbol FROM historical_prices
             WHERE symbol = ?1 AND close_time >= ?2 AND close_time <= ?3
             ORDER BY close_time DESC
             LIMIT 1",
            params![symbol, from_time, to_time],
            |row| {
                Ok(Price {
                    close_time: row.get(0)?,
                    close: row.get(1)?,
                    symbol: row.get(2)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
}
/// Newest stored close of `symbol` at or before `timestamp`.
#[allow(dead_code)] // Kept as the repository read contract; tests call it directly.
pub fn latest_price_at_or_before(
    database: &Database,
    symbol: &str,
    timestamp: i64,
) -> Result<Option<Price>, DatabaseError> {
    find_latest_price_between(database, symbol, 0, timestamp)
}
/// Newest stored close of `symbol`, regardless of how old it is.
///
/// The live price sources cannot be reached without connectivity, so the
/// latest-price resolution falls back to this row and keeps the fiat display
/// working with the freshest value the database holds.
pub fn find_latest_price(
    database: &Database,
    symbol: &str,
) -> Result<Option<Price>, DatabaseError> {
    let connection = database.connection()?;
    connection
        .query_row(
            "SELECT close_time, close, symbol FROM historical_prices
             WHERE symbol = ?1
             ORDER BY close_time DESC
             LIMIT 1",
            params![symbol],
            |row| {
                Ok(Price {
                    close_time: row.get(0)?,
                    close: row.get(1)?,
                    symbol: row.get(2)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
}
/// Persist a price. The primary key keeps the first value for a
/// `(symbol, close_time)` pair; `Ok(true)` reports an actual insert.
pub fn store_price(database: &Database, price: &Price) -> Result<bool, DatabaseError> {
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let inserted = transaction.execute(
        "INSERT INTO historical_prices (close_time, close, symbol)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(symbol, close_time) DO NOTHING",
        params![price.close_time, price.close, price.symbol],
    )?;
    if inserted == 1 {
        refresh_for_price_change_tx(&transaction, price.close_time, &price.symbol)?;
    }
    transaction.commit()?;
    Ok(inserted == 1)
}
/// Refresh cost-basis lots affected by a single inserted or updated USD
/// price close. The changed close applies to timestamps from `close_time`
/// until the next stored close of the same symbol.
fn refresh_for_price_change_tx(
    transaction: &Transaction<'_>,
    close_time: i64,
    symbol: &str,
) -> Result<(), DatabaseError> {
    if symbol != crate::domain::price::USD_SYMBOL {
        return Ok(());
    }
    let next_close: Option<i64> = transaction.query_row(
        "SELECT MIN(close_time) FROM historical_prices
         WHERE symbol = ?1 AND close_time > ?2",
        params![symbol, close_time],
        |row| row.get(0),
    )?;
    let to_time = next_close
        .map(|next| next.saturating_sub(1))
        .unwrap_or(i64::MAX);
    cost_basis_repository::refresh_lots_for_timestamps_tx(transaction, close_time, to_time)?;
    Ok(())
}
/// Refresh cost-basis lots affected by deleting every snapshot at
/// `close_times`. Deleting the earliest close changes timestamps until the
/// next surviving close after the latest deleted snapshot.
fn refresh_for_deleted_price_times_tx(
    transaction: &Transaction<'_>,
    close_times: &[i64],
) -> Result<(), DatabaseError> {
    let Some(&first) = close_times.iter().min() else {
        return Ok(());
    };
    let Some(&last) = close_times.iter().max() else {
        return Ok(());
    };
    let next_close: Option<i64> = transaction.query_row(
        "SELECT MIN(close_time) FROM historical_prices
         WHERE symbol = ?1 AND close_time > ?2",
        params![crate::domain::price::USD_SYMBOL, last],
        |row| row.get(0),
    )?;
    let to_time = next_close
        .map(|next| next.saturating_sub(1))
        .unwrap_or(i64::MAX);
    cost_basis_repository::refresh_lots_for_timestamps_tx(transaction, first, to_time)?;
    Ok(())
}
/// Filters, paging, and sorting of a [`list_prices`] call.
#[derive(Debug, Clone, Default)]
pub struct PriceListQuery<'a> {
    pub symbol: &'a str,
    pub limit: u32,
    pub offset: u64,
    /// Inclusive close-time bounds; a bound of `0` or less leaves that side
    /// of the range open.
    pub from_time: i64,
    pub to_time: i64,
    /// Column of the [`PriceSortColumn`] allowlist and direction; `None` is
    /// the default order, newest close first.
    pub sort: Option<(PriceSortColumn, SortDirection)>,
}
/// Read one page of the stored history matching `query`. Each row carries
/// the other symbols stored at the same close time (sorted by code), read
/// through the `idx_historical_prices_close_time` index.
pub fn list_prices(
    database: &Database,
    query: &PriceListQuery<'_>,
) -> Result<Vec<PriceRow>, DatabaseError> {
    let offset = i64::try_from(query.offset).unwrap_or(i64::MAX);
    let (column, direction) = query
        .sort
        .map(|(column, direction)| (column.order_expression(), direction.as_sql()))
        .unwrap_or(("close_time", "DESC"));
    let sql = format!(
        "SELECT close_time, close, symbol,
                (SELECT GROUP_CONCAT(other_symbol) FROM (
                    SELECT other.symbol AS other_symbol
                    FROM historical_prices AS other
                    WHERE other.close_time = historical_prices.close_time
                      AND other.symbol != historical_prices.symbol
                    ORDER BY other.symbol))
         FROM historical_prices
         WHERE {LIST_WHERE}
         ORDER BY {column} {direction}, close_time {direction}
         LIMIT ?4 OFFSET ?5",
    );
    let connection = database.connection()?;
    let mut statement = connection.prepare(&sql)?;
    let rows = statement
        .query_map(
            params![
                query.symbol,
                query.from_time,
                query.to_time,
                query.limit,
                offset
            ],
            |row| {
                let other_symbols: Option<String> = row.get(3)?;
                Ok(PriceRow {
                    price: Price {
                        close_time: row.get(0)?,
                        close: row.get(1)?,
                        symbol: row.get(2)?,
                    },
                    other_symbols: other_symbols
                        .map(|joined| joined.split(',').map(str::to_string).collect())
                        .unwrap_or_default(),
                })
            },
        )?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}
/// Count the stored rows of `symbol`, across all pages. The bounds follow
/// the same conventions as [`list_prices`].
pub fn count_prices(
    database: &Database,
    symbol: &str,
    from_time: i64,
    to_time: i64,
) -> Result<u64, DatabaseError> {
    let sql = format!(
        "SELECT COUNT(*) FROM historical_prices
         WHERE {LIST_WHERE}",
    );
    let connection = database.connection()?;
    let count: i64 =
        connection.query_row(&sql, params![symbol, from_time, to_time], |row| row.get(0))?;
    Ok(count.max(0) as u64)
}
/// All stored rows of `symbol` within `[from_time, to_time]`, oldest first:
/// the source rows of a bulk conversion sync.
pub fn list_prices_in_range(
    database: &Database,
    symbol: &str,
    from_time: i64,
    to_time: i64,
) -> Result<Vec<Price>, DatabaseError> {
    let connection = database.connection()?;
    let mut statement = connection.prepare(
        "SELECT close_time, close, symbol FROM historical_prices
         WHERE symbol = ?1 AND close_time >= ?2 AND close_time <= ?3
         ORDER BY close_time",
    )?;
    let rows = statement
        .query_map(params![symbol, from_time, to_time], |row| {
            Ok(Price {
                close_time: row.get(0)?,
                close: row.get(1)?,
                symbol: row.get(2)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}
/// Store many prices in a single transaction: the unit of work of a bulk
/// sync. Returns the number of rows
/// actually inserted; existing `(symbol, close_time)` rows are left
/// untouched, like [`store_price`].
pub fn store_prices_bulk(database: &Database, prices: &[Price]) -> Result<u64, DatabaseError> {
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut inserted = 0_u64;
    let mut inserted_usd_close_times = Vec::new();
    {
        let mut statement = transaction.prepare(
            "INSERT INTO historical_prices (close_time, close, symbol)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(symbol, close_time) DO NOTHING",
        )?;
        for price in prices {
            let changed =
                statement.execute(params![price.close_time, price.close, price.symbol])? as u64;
            inserted += changed;
            if changed == 1 && price.symbol == crate::domain::price::USD_SYMBOL {
                inserted_usd_close_times.push(price.close_time);
            }
        }
    }
    if let (Some(&first), Some(&last)) = (
        inserted_usd_close_times.iter().min(),
        inserted_usd_close_times.iter().max(),
    ) {
        let next_close: Option<i64> = transaction.query_row(
            "SELECT MIN(close_time) FROM historical_prices
             WHERE symbol = ?1 AND close_time > ?2",
            params![crate::domain::price::USD_SYMBOL, last],
            |row| row.get(0),
        )?;
        let to_time = next_close
            .map(|next| next.saturating_sub(1))
            .unwrap_or(i64::MAX);
        cost_basis_repository::refresh_lots_for_timestamps_tx(&transaction, first, to_time)?;
    }
    transaction.commit()?;
    Ok(inserted)
}
/// Update the close of a stored price; `Ok(true)` reports the row existed.
pub fn update_price(database: &Database, price: &Price) -> Result<bool, DatabaseError> {
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let updated = transaction.execute(
        "UPDATE historical_prices SET close = ?1
         WHERE symbol = ?2 AND close_time = ?3",
        params![price.close, price.symbol, price.close_time],
    )?;
    if updated == 1 {
        refresh_for_price_change_tx(&transaction, price.close_time, &price.symbol)?;
    }
    transaction.commit()?;
    Ok(updated == 1)
}
/// Delete every stored price at the given close times in one transaction.
///
/// A close time identifies a whole snapshot: `historical_prices` stores one
/// row per symbol at the same moment, so deleting the close time removes every
/// currency stored there, not only the row selected in the table. Other close
/// times are untouched. Returns the number of deleted rows.
pub fn delete_prices(database: &Database, close_times: &[i64]) -> Result<usize, DatabaseError> {
    if close_times.is_empty() {
        return Ok(0);
    }
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut deleted = 0_usize;
    {
        let mut statement =
            transaction.prepare("DELETE FROM historical_prices WHERE close_time = ?1")?;
        for close_time in close_times {
            deleted += statement.execute([close_time])?;
        }
    }
    refresh_for_deleted_price_times_tx(&transaction, close_times)?;
    transaction.commit()?;
    Ok(deleted)
}
/// Time span of the stored history of `symbol`: the oldest and newest close
/// time, or `None` when the symbol has no rows.
pub fn price_series_range(
    database: &Database,
    symbol: &str,
) -> Result<Option<(i64, i64)>, DatabaseError> {
    let connection = database.connection()?;
    let (first, last) = connection.query_row(
        "SELECT MIN(close_time), MAX(close_time) FROM historical_prices
         WHERE symbol = ?1",
        [symbol],
        |row| Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, Option<i64>>(1)?)),
    )?;
    Ok(first.zip(last))
}
/// Bounds of the source close times that are missing from `target_symbol`.
///
/// The operation behind the default-currency preparation: the preferred
/// source is the stored USD history, and the target is whichever currency
/// the user selected. Returns `None` when the target already covers every
/// source close time in the range, so an up-to-date currency needs no network
/// call.
pub fn missing_price_range(
    database: &Database,
    source_symbol: &str,
    target_symbol: &str,
    from_time: i64,
    to_time: i64,
) -> Result<Option<(i64, i64)>, DatabaseError> {
    let connection = database.connection()?;
    let (first, last) = connection.query_row(
        "SELECT MIN(source.close_time), MAX(source.close_time)
         FROM historical_prices source
         WHERE source.symbol = ?1
           AND source.close_time >= ?2
           AND source.close_time <= ?3
           AND NOT EXISTS (
               SELECT 1 FROM historical_prices target
               WHERE target.symbol = ?4 AND target.close_time = source.close_time
           )",
        params![source_symbol, from_time, to_time, target_symbol],
        |row| Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, Option<i64>>(1)?)),
    )?;
    Ok(first.zip(last))
}
/// Bucketed average closes of `symbol` within `[from_time, to_time]`, oldest
/// first. Rows are grouped into fixed-width time buckets of
/// `bucket_width_seconds` (at least 1) and averaged, which bounds the number
/// of returned points regardless of how many raw rows the window holds.
pub fn price_series(
    database: &Database,
    symbol: &str,
    from_time: i64,
    to_time: i64,
    bucket_width_seconds: i64,
) -> Result<Vec<Price>, DatabaseError> {
    let bucket_width = bucket_width_seconds.max(1);
    let connection = database.connection()?;
    let mut statement = connection.prepare(
        "SELECT (close_time / ?4) * ?4 AS bucket, AVG(close)
         FROM historical_prices
         WHERE symbol = ?1 AND close_time >= ?2 AND close_time <= ?3
         GROUP BY bucket
         ORDER BY bucket",
    )?;
    let rows = statement
        .query_map(params![symbol, from_time, to_time, bucket_width], |row| {
            Ok(Price {
                close_time: row.get(0)?,
                close: row.get(1)?,
                symbol: symbol.to_string(),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}
/// Read the stored prices of the other symbols at the same close time: the
/// conversions shown by the historical prices table for one row.
pub fn list_conversions(
    database: &Database,
    close_time: i64,
    exclude_symbol: &str,
) -> Result<Vec<Price>, DatabaseError> {
    let connection = database.connection()?;
    let mut statement = connection.prepare(
        "SELECT close_time, close, symbol FROM historical_prices
         WHERE close_time = ?1 AND symbol != ?2
         ORDER BY symbol",
    )?;
    let rows = statement
        .query_map(params![close_time, exclude_symbol], |row| {
            Ok(Price {
                close_time: row.get(0)?,
                close: row.get(1)?,
                symbol: row.get(2)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn store_then_find_round_trips_and_store_is_idempotent() {
        let database = Database::open_in_memory().unwrap();
        let price = Price {
            symbol: "USD".to_string(),
            close_time: 1_514_768_099,
            close: 13556.15,
        };
        assert!(store_price(&database, &price).unwrap());
        assert!(!store_price(&database, &price).unwrap());
        assert_eq!(
            find_price(&database, "USD", 1_514_768_099).unwrap(),
            Some(price)
        );
        assert_eq!(find_price(&database, "EUR", 1_514_768_099).unwrap(), None);
    }
    fn store(symbol: &str, close_time: i64, close: f64) -> Price {
        Price {
            symbol: symbol.to_string(),
            close_time,
            close,
        }
    }
    #[test]
    fn find_latest_price_between_reads_the_newest_row_in_the_window() {
        let database = Database::open_in_memory().unwrap();
        for (close_time, close) in [(100, 1.0), (200, 2.0), (500, 5.0)] {
            store_price(&database, &store("USD", close_time, close)).unwrap();
        }
        store_price(&database, &store("EUR", 450, 4.5)).unwrap();
        assert_eq!(
            find_latest_price_between(&database, "USD", 100, 500).unwrap(),
            Some(store("USD", 500, 5.0)),
        );
        assert_eq!(
            find_latest_price_between(&database, "USD", 150, 250).unwrap(),
            Some(store("USD", 200, 2.0)),
        );
        assert_eq!(
            find_latest_price_between(&database, "USD", 501, 900).unwrap(),
            None
        );
        assert_eq!(
            find_latest_price_between(&database, "USD", 500, 100).unwrap(),
            None
        );
        assert_eq!(
            find_latest_price_between(&database, "GBP", 0, 500).unwrap(),
            None
        );
    }
    #[test]
    fn find_latest_price_reads_the_newest_row_of_the_symbol() -> Result<(), DatabaseError> {
        let database = Database::open_in_memory()?;
        for (close_time, close) in [(100, 1.0), (500, 5.0), (200, 2.0)] {
            store_price(&database, &store("USD", close_time, close))?;
        }
        store_price(&database, &store("EUR", 900, 9.0))?;
        assert_eq!(
            find_latest_price(&database, "USD")?,
            Some(store("USD", 500, 5.0)),
        );
        assert_eq!(
            find_latest_price(&database, "EUR")?,
            Some(store("EUR", 900, 9.0)),
        );
        assert_eq!(find_latest_price(&database, "GBP")?, None);
        Ok(())
    }
    fn row(symbol: &str, close_time: i64, close: f64, other_symbols: &[&str]) -> PriceRow {
        PriceRow {
            price: store(symbol, close_time, close),
            other_symbols: other_symbols
                .iter()
                .map(|symbol| symbol.to_string())
                .collect(),
        }
    }
    /// Unsorted, unfiltered list call: the defaults of the shared table
    /// contract (newest close first).
    fn list(database: &Database, symbol: &str, limit: u32, offset: u64) -> Vec<PriceRow> {
        list_prices(
            database,
            &PriceListQuery {
                symbol,
                limit,
                offset,
                ..Default::default()
            },
        )
        .unwrap()
    }
    #[test]
    fn list_prices_pages_newest_first_within_one_symbol() {
        let database = Database::open_in_memory().unwrap();
        for (close_time, close) in [(100, 1.0), (200, 2.0), (300, 3.0), (400, 4.0)] {
            store_price(&database, &store("USD", close_time, close)).unwrap();
        }
        store_price(&database, &store("EUR", 400, 5.0)).unwrap();
        let first = list(&database, "USD", 2, 0);
        let second = list(&database, "USD", 2, 2);
        let beyond = list(&database, "USD", 2, 4);
        assert_eq!(
            first,
            [row("USD", 400, 4.0, &["EUR"]), row("USD", 300, 3.0, &[])]
        );
        assert_eq!(
            second,
            [row("USD", 200, 2.0, &[]), row("USD", 100, 1.0, &[])]
        );
        assert!(beyond.is_empty());
        assert_eq!(count_prices(&database, "USD", 0, 0).unwrap(), 4);
        assert_eq!(count_prices(&database, "EUR", 0, 0).unwrap(), 1);
        assert_eq!(count_prices(&database, "RON", 0, 0).unwrap(), 0);
    }
    #[test]
    fn list_prices_reports_the_other_symbols_at_each_close_time_sorted() {
        let database = Database::open_in_memory().unwrap();
        store_price(&database, &store("USD", 100, 1.0)).unwrap();
        store_price(&database, &store("EUR", 100, 0.9)).unwrap();
        store_price(&database, &store("GBP", 100, 0.8)).unwrap();
        store_price(&database, &store("USD", 200, 2.0)).unwrap();
        let page = list(&database, "USD", 10, 0);
        assert_eq!(
            page,
            [
                row("USD", 200, 2.0, &[]),
                row("USD", 100, 1.0, &["EUR", "GBP"])
            ],
        );
        assert_eq!(
            list(&database, "EUR", 10, 0),
            [row("EUR", 100, 0.9, &["GBP", "USD"])],
        );
    }
    #[test]
    fn list_and_count_respect_the_time_bounds() {
        let database = Database::open_in_memory().unwrap();
        for (close_time, close) in [(100, 1.0), (200, 2.0), (300, 3.0), (400, 4.0)] {
            store_price(&database, &store("USD", close_time, close)).unwrap();
        }
        let bounded = list_prices(
            &database,
            &PriceListQuery {
                symbol: "USD",
                limit: 10,
                from_time: 200,
                to_time: 300,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            bounded,
            [row("USD", 300, 3.0, &[]), row("USD", 200, 2.0, &[])]
        );
        assert_eq!(count_prices(&database, "USD", 200, 300).unwrap(), 2);
        assert_eq!(count_prices(&database, "USD", 300, 0).unwrap(), 2);
        assert_eq!(count_prices(&database, "USD", 0, 200).unwrap(), 2);
        assert!(list_prices(
            &database,
            &PriceListQuery {
                symbol: "USD",
                limit: 10,
                from_time: 300,
                to_time: 200,
                ..Default::default()
            },
        )
        .unwrap()
        .is_empty(),);
    }
    #[test]
    fn list_prices_sorts_by_the_allowlisted_columns_in_typed_order() {
        let database = Database::open_in_memory().unwrap();
        store_price(&database, &store("USD", 200, 10.0)).unwrap();
        store_price(&database, &store("USD", 100, 2.0)).unwrap();
        store_price(&database, &store("USD", 300, 100.0)).unwrap();
        let by_date_asc = list_prices(
            &database,
            &PriceListQuery {
                symbol: "USD",
                limit: 10,
                sort: Some((PriceSortColumn::CloseTime, SortDirection::Asc)),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            by_date_asc,
            [
                row("USD", 100, 2.0, &[]),
                row("USD", 200, 10.0, &[]),
                row("USD", 300, 100.0, &[]),
            ],
        );
        let by_price_desc = list_prices(
            &database,
            &PriceListQuery {
                symbol: "USD",
                limit: 10,
                sort: Some((PriceSortColumn::Close, SortDirection::Desc)),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            by_price_desc,
            [
                row("USD", 300, 100.0, &[]),
                row("USD", 200, 10.0, &[]),
                row("USD", 100, 2.0, &[]),
            ],
        );
    }
    #[test]
    fn sort_keys_parse_from_the_client_facing_allowlist() {
        assert_eq!(
            PriceSortColumn::from_key("date"),
            Some(PriceSortColumn::CloseTime)
        );
        assert_eq!(
            PriceSortColumn::from_key("price"),
            Some(PriceSortColumn::Close)
        );
        assert_eq!(PriceSortColumn::from_key("symbol"), None);
        assert_eq!(PriceSortColumn::from_key("close; DROP TABLE"), None);
    }
    #[test]
    fn list_prices_in_range_reads_oldest_first_for_bulk_sync() {
        let database = Database::open_in_memory().unwrap();
        store_price(&database, &store("USD", 300, 3.0)).unwrap();
        store_price(&database, &store("USD", 100, 1.0)).unwrap();
        store_price(&database, &store("USD", 200, 2.0)).unwrap();
        store_price(&database, &store("USD", 900, 9.0)).unwrap();
        store_price(&database, &store("EUR", 200, 1.8)).unwrap();
        assert_eq!(
            list_prices_in_range(&database, "USD", 100, 300).unwrap(),
            [
                store("USD", 100, 1.0),
                store("USD", 200, 2.0),
                store("USD", 300, 3.0)
            ],
        );
        assert!(list_prices_in_range(&database, "USD", 400, 500)
            .unwrap()
            .is_empty());
    }
    #[test]
    fn store_prices_bulk_inserts_in_one_transaction_and_skips_conflicts() {
        let database = Database::open_in_memory().unwrap();
        store_price(&database, &store("EUR", 200, 1.8)).unwrap();
        let batch = [
            store("EUR", 100, 1.5),
            store("EUR", 200, 9.9),
            store("EUR", 300, 1.7),
        ];
        let inserted = store_prices_bulk(&database, &batch).unwrap();
        assert_eq!(inserted, 2);
        assert_eq!(
            find_price(&database, "EUR", 200).unwrap(),
            Some(store("EUR", 200, 1.8)),
        );
        assert_eq!(count_prices(&database, "EUR", 0, 0).unwrap(), 3);
        assert_eq!(store_prices_bulk(&database, &[]).unwrap(), 0);
    }
    #[test]
    fn update_price_changes_only_the_target_row() {
        let database = Database::open_in_memory().unwrap();
        store_price(&database, &store("USD", 200, 2.0)).unwrap();
        store_price(&database, &store("EUR", 200, 1.8)).unwrap();
        assert!(update_price(&database, &store("USD", 200, 2.5)).unwrap());
        assert_eq!(
            find_price(&database, "USD", 200).unwrap(),
            Some(store("USD", 200, 2.5)),
        );
        assert_eq!(
            find_price(&database, "EUR", 200).unwrap(),
            Some(store("EUR", 200, 1.8)),
        );
        assert!(!update_price(&database, &store("USD", 999, 2.5)).unwrap());
        assert_eq!(count_prices(&database, "USD", 0, 0).unwrap(), 1);
    }
    #[test]
    fn delete_prices_removes_every_symbol_at_the_selected_close_times() {
        let database = Database::open_in_memory().unwrap();
        store_price(&database, &store("USD", 100, 1.0)).unwrap();
        store_price(&database, &store("EUR", 100, 0.9)).unwrap();
        store_price(&database, &store("GBP", 100, 0.8)).unwrap();
        store_price(&database, &store("USD", 200, 2.0)).unwrap();
        store_price(&database, &store("EUR", 300, 2.7)).unwrap();
        assert_eq!(delete_prices(&database, &[100, 300, 999]).unwrap(), 4);
        assert_eq!(count_prices(&database, "USD", 0, 0).unwrap(), 1);
        assert_eq!(count_prices(&database, "EUR", 0, 0).unwrap(), 0);
        assert_eq!(count_prices(&database, "GBP", 0, 0).unwrap(), 0);
        assert_eq!(
            find_price(&database, "USD", 200).unwrap(),
            Some(store("USD", 200, 2.0)),
        );
        assert_eq!(delete_prices(&database, &[]).unwrap(), 0);
        assert_eq!(count_prices(&database, "USD", 0, 0).unwrap(), 1);
    }
    #[test]
    fn price_series_range_spans_the_history_of_one_symbol() {
        let database = Database::open_in_memory().unwrap();
        assert_eq!(price_series_range(&database, "USD").unwrap(), None);
        store_price(&database, &store("USD", 200, 2.0)).unwrap();
        store_price(&database, &store("USD", 400, 4.0)).unwrap();
        store_price(&database, &store("USD", 300, 3.0)).unwrap();
        store_price(&database, &store("EUR", 100, 1.0)).unwrap();
        assert_eq!(
            price_series_range(&database, "USD").unwrap(),
            Some((200, 400))
        );
    }
    #[test]
    fn missing_price_range_reports_only_source_times_absent_from_the_target() {
        let database = Database::open_in_memory().unwrap();
        for (close_time, close) in [(100, 1.0), (200, 2.0), (300, 3.0)] {
            store_price(&database, &store("USD", close_time, close)).unwrap();
        }
        assert_eq!(
            missing_price_range(&database, "USD", "EUR", 0, i64::MAX).unwrap(),
            Some((100, 300)),
        );
        store_price(&database, &store("EUR", 100, 0.9)).unwrap();
        store_price(&database, &store("EUR", 300, 2.7)).unwrap();
        assert_eq!(
            missing_price_range(&database, "USD", "EUR", 0, i64::MAX).unwrap(),
            Some((200, 200)),
        );
        store_price(&database, &store("EUR", 200, 1.8)).unwrap();
        assert_eq!(
            missing_price_range(&database, "USD", "EUR", 0, i64::MAX).unwrap(),
            None,
        );
        assert_eq!(
            missing_price_range(&database, "USD", "EUR", 250, i64::MAX).unwrap(),
            None,
        );
    }
    #[test]
    fn price_series_averages_fixed_width_buckets_oldest_first() {
        let database = Database::open_in_memory().unwrap();
        store_price(&database, &store("USD", 100, 1.0)).unwrap();
        store_price(&database, &store("USD", 140, 3.0)).unwrap();
        store_price(&database, &store("USD", 260, 5.0)).unwrap();
        store_price(&database, &store("USD", 900, 9.0)).unwrap();
        store_price(&database, &store("EUR", 120, 2.0)).unwrap();
        let series = price_series(&database, "USD", 100, 300, 100).unwrap();
        assert_eq!(series.len(), 2);
        assert_eq!(series[0].close_time, 100);
        assert_eq!(series[0].close, 2.0);
        assert_eq!(series[1].close_time, 200);
        assert_eq!(series[1].close, 5.0);
        assert!(series.iter().all(|price| price.symbol == "USD"));
        let collapsed = price_series(&database, "USD", 100, 300, 10_000).unwrap();
        assert_eq!(collapsed.len(), 1);
        assert_eq!(collapsed[0].close, 3.0);
    }
    #[test]
    fn list_conversions_reads_other_symbols_of_the_same_close_time() {
        let database = Database::open_in_memory().unwrap();
        store_price(&database, &store("USD", 200, 2.0)).unwrap();
        store_price(&database, &store("EUR", 200, 1.8)).unwrap();
        store_price(&database, &store("AUD", 200, 3.0)).unwrap();
        store_price(&database, &store("EUR", 300, 1.9)).unwrap();
        assert_eq!(
            list_conversions(&database, 200, "USD").unwrap(),
            [store("AUD", 200, 3.0), store("EUR", 200, 1.8)],
        );
        assert_eq!(
            list_conversions(&database, 200, "EUR").unwrap(),
            [store("AUD", 200, 3.0), store("USD", 200, 2.0)],
        );
        assert!(list_conversions(&database, 999, "USD").unwrap().is_empty());
    }
}
