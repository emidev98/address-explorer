//! SQL access to the historical fiat-rate cache used by exchange imports.
use super::cost_basis as cost_basis_repository;
use crate::data::{Database, DatabaseError};
use crate::domain::civil_time;
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
/// Cached rate for a currency pair on a calendar date.
#[derive(Debug, Clone, PartialEq)]
pub struct CachedFiatRate {
    pub date: String,
    pub rate: f64,
}
/// Find the latest cached rate at or before `date` for a pair.
pub fn latest_rate(
    database: &Database,
    base: &str,
    quote: &str,
    date: &str,
) -> Result<Option<CachedFiatRate>, DatabaseError> {
    let connection = database.connection()?;
    connection
        .query_row(
            "SELECT rate_date, rate FROM fiat_exchange_rates
             WHERE base = ?1 AND quote = ?2 AND rate_date <= ?3
             ORDER BY rate_date DESC LIMIT 1",
            params![base, quote, date],
            |row| {
                Ok(CachedFiatRate {
                    date: row.get(0)?,
                    rate: row.get(1)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
}
/// Reprice provider lots after a USD-quoted rate at `date` was written. The
/// changed rate applies to ledger rows from that calendar day until the next
/// stored rate of the same pair.
fn refresh_for_rate_tx(
    transaction: &Transaction<'_>,
    base: &str,
    quote: &str,
    date: &str,
) -> Result<(), DatabaseError> {
    if !quote
        .trim()
        .eq_ignore_ascii_case(crate::domain::price::USD_SYMBOL)
    {
        return Ok(());
    }
    let Some(from_time) = civil_time::parse_date(date) else {
        return Ok(());
    };
    let base = base.trim().to_ascii_uppercase();
    let quote = quote.trim().to_ascii_uppercase();
    let next_date: Option<String> = transaction.query_row(
        "SELECT MIN(rate_date) FROM fiat_exchange_rates
         WHERE base = ?1 AND quote = ?2 AND rate_date > ?3",
        params![base, quote, date],
        |row| row.get(0),
    )?;
    let to_time = next_date
        .as_deref()
        .and_then(civil_time::parse_date)
        .map(|next| next.saturating_sub(1))
        .unwrap_or(i64::MAX);
    cost_basis_repository::refresh_lots_for_timestamps_tx(transaction, from_time, to_time)?;
    Ok(())
}
/// Insert or refresh one cached rate.
pub fn upsert_rate(
    database: &Database,
    base: &str,
    quote: &str,
    date: &str,
    rate: f64,
    fetched_at: i64,
) -> Result<(), DatabaseError> {
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.execute(
        "INSERT INTO fiat_exchange_rates (base, quote, rate_date, rate, fetched_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(base, quote, rate_date) DO UPDATE SET
             rate = excluded.rate, fetched_at = excluded.fetched_at",
        params![base, quote, date, rate, fetched_at],
    )?;
    refresh_for_rate_tx(&transaction, base, quote, date)?;
    transaction.commit()?;
    Ok(())
}
/// Insert several rates atomically.
pub fn upsert_rates(
    database: &Database,
    rates: &[(String, String, String, f64)],
    fetched_at: i64,
) -> Result<(), DatabaseError> {
    if rates.is_empty() {
        return Ok(());
    }
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for (base, quote, date, rate) in rates {
        transaction.execute(
            "INSERT INTO fiat_exchange_rates (base, quote, rate_date, rate, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(base, quote, rate_date) DO UPDATE SET
                 rate = excluded.rate, fetched_at = excluded.fetched_at",
            params![base, quote, date, rate, fetched_at],
        )?;
    }
    let mut affected: Option<(i64, i64)> = None;
    for (base, quote, date, _) in rates {
        if !quote
            .trim()
            .eq_ignore_ascii_case(crate::domain::price::USD_SYMBOL)
        {
            continue;
        }
        let Some(from_time) = civil_time::parse_date(date) else {
            continue;
        };
        let next_date: Option<String> = transaction.query_row(
            "SELECT MIN(rate_date) FROM fiat_exchange_rates
             WHERE base = ?1 AND quote = ?2 AND rate_date > ?3",
            params![
                base.trim().to_ascii_uppercase(),
                quote.trim().to_ascii_uppercase(),
                date
            ],
            |row| row.get(0),
        )?;
        let to_time = next_date
            .as_deref()
            .and_then(civil_time::parse_date)
            .map(|next| next.saturating_sub(1))
            .unwrap_or(i64::MAX);
        affected = Some(match affected {
            Some((first, last)) => (first.min(from_time), last.max(to_time)),
            None => (from_time, to_time),
        });
    }
    if let Some((from_time, to_time)) = affected {
        cost_basis_repository::refresh_lots_for_timestamps_tx(&transaction, from_time, to_time)?;
    }
    transaction.commit()?;
    Ok(())
}
