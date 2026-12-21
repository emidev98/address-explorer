//! Cost-basis domain: persisted lot shapes, FIFO consumption, short lots,
//! coverage, and warning copy.
//!
//! All monetary bases on [`CostBasisLot`] are unit prices per BTC in the
//! requested display currency. The persisted rows carry USD values; the
//! application converts them once before feeding them to the calculator.
#![cfg_attr(not(feature = "server"), allow(dead_code))]
use crate::domain::address::AddressScopeFilter;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
/// Query of the addresses cost-basis endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AddressCostBasisQuery {
    pub scope: AddressScopeFilter,
    pub currency: String,
}
/// Unrealized gain/loss inputs of the addresses page: holdings, how many of
/// them carry a stored acquisition price, their total cost basis, coverage,
/// and any data-quality warnings.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AddressCostBasis {
    pub currency: String,
    pub holdings_sats: i64,
    pub priced_sats: i64,
    pub unpriced_sats: i64,
    pub cost_basis: f64,
    pub coverage_percent: Option<f64>,
    pub warnings: Vec<CostBasisWarning>,
}
/// Visible data-quality warning of a cost-basis calculation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CostBasisWarning {
    RateLimited { count: i64 },
    ApproximateLink { count: i64 },
    MissingPrice { sats: i64 },
    BalanceMismatch { sats: i64 },
}
/// One open cost-basis lot: positive sats are held inventory, negative sats
/// are a short created by a disposal that exceeded the FIFO queue.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CostBasisLot {
    pub sats: i64,
    pub basis: Option<f64>,
}
/// FIFO queue of one exchange provider, pooled across all of its accounts.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CostProvider {
    pub provider_id: i64,
    pub lots: VecDeque<CostBasisLot>,
}
/// Apply an acquisition to a FIFO queue. A later acquisition covers open
/// shorts before adding a positive lot.
pub fn fifo_acquire(queue: &mut VecDeque<CostBasisLot>, sats: i64, basis: Option<f64>) {
    let mut remaining = sats.max(0);
    while remaining > 0 {
        let covers_short = queue.front().is_some_and(|lot| lot.sats < 0);
        if !covers_short {
            break;
        }
        let Some(front) = queue.front_mut() else {
            break;
        };
        let cover = remaining.min(front.sats.saturating_abs());
        front.sats += cover;
        remaining -= cover;
        if front.sats == 0 {
            queue.pop_front();
        }
    }
    if remaining > 0 {
        queue.push_back(CostBasisLot {
            sats: remaining,
            basis,
        });
    }
}
/// Apply a disposal to a FIFO queue and return the consumed slices oldest
/// first. When the queue runs out, the remainder becomes a negative short lot
/// whose basis is the disposal price.
pub fn fifo_dispose(
    queue: &mut VecDeque<CostBasisLot>,
    sats: i64,
    disposal_basis: Option<f64>,
) -> Vec<CostBasisLot> {
    let mut remaining = sats.max(0);
    let mut consumed = Vec::new();
    while remaining > 0 {
        let has_inventory = queue.front().is_some_and(|lot| lot.sats > 0);
        if !has_inventory {
            break;
        }
        let Some(front) = queue.front_mut() else {
            break;
        };
        let take = remaining.min(front.sats);
        consumed.push(CostBasisLot {
            sats: take,
            basis: front.basis,
        });
        front.sats -= take;
        remaining -= take;
        if front.sats == 0 {
            queue.pop_front();
        }
    }
    if remaining > 0 {
        queue.push_back(CostBasisLot {
            sats: -remaining,
            basis: disposal_basis,
        });
    }
    consumed
}
/// Coverage percentage of priced sats over all sats, or `None` when there are
/// no holdings.
pub fn coverage_percent(priced_sats: i64, unpriced_sats: i64) -> Option<f64> {
    let priced = priced_sats.max(0);
    let total = priced.saturating_add(unpriced_sats.max(0));
    if total == 0 {
        None
    } else {
        Some(priced as f64 / total as f64 * 100.0)
    }
}
/// Summarize owner buckets into the endpoint response. Each bucket is the
/// owner's open lots and stored balance; a difference between the two becomes
/// unpriced sats and a [`CostBasisWarning::BalanceMismatch`].
pub fn summarize_buckets(
    currency: String,
    holdings_sats: i64,
    buckets: &[(Vec<CostBasisLot>, i64)],
    mut warnings: Vec<CostBasisWarning>,
) -> AddressCostBasis {
    let mut priced_sats: i64 = 0;
    let mut unpriced_sats: i64 = 0;
    let mut cost_basis = 0.0_f64;
    let mut mismatch_sats: i64 = 0;
    for (lots, balance_sats) in buckets {
        let mut signed_sats: i64 = 0;
        for lot in lots {
            signed_sats = signed_sats.saturating_add(lot.sats);
            let absolute = lot.sats.saturating_abs();
            let usable_basis = lot.basis.filter(|basis| basis.is_finite() && *basis > 0.0);
            match usable_basis {
                Some(basis) => {
                    priced_sats = priced_sats.saturating_add(absolute);
                    cost_basis += lot.sats as f64 / 100_000_000.0 * basis;
                }
                None => {
                    unpriced_sats = unpriced_sats.saturating_add(absolute);
                }
            }
        }
        let difference = balance_sats.saturating_sub(signed_sats);
        if difference != 0 {
            let missing = difference.saturating_abs();
            unpriced_sats = unpriced_sats.saturating_add(missing);
            mismatch_sats = mismatch_sats.saturating_add(missing);
        }
    }
    if mismatch_sats > 0 {
        warnings.push(CostBasisWarning::BalanceMismatch {
            sats: mismatch_sats,
        });
    }
    AddressCostBasis {
        currency,
        holdings_sats,
        priced_sats,
        unpriced_sats,
        cost_basis,
        coverage_percent: coverage_percent(priced_sats, unpriced_sats),
        warnings,
    }
}
/// User-facing copy of one cost-basis warning.
pub fn warning_message(warning: &CostBasisWarning) -> String {
    match warning {
        CostBasisWarning::RateLimited { count } => format!(
            "{count} addresses stopped on the mempool rate limit; their cost basis may be incomplete."
        ),
        CostBasisWarning::ApproximateLink { count } => {
            format!("{count} linked withdrawals use an approximate amount/date match.")
        }
        CostBasisWarning::MissingPrice { sats } => {
            format!("{sats} sats have no stored acquisition price and add to the gain at zero basis.")
        }
        CostBasisWarning::BalanceMismatch { sats } => {
            format!("{sats} sats in the stored balance have no matching transaction history.")
        }
    }
}
/// User-facing copy of every warning, in response order.
pub fn warning_messages(warnings: &[CostBasisWarning]) -> Vec<String> {
    warnings.iter().map(warning_message).collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    fn lot(sats: i64, basis: Option<f64>) -> CostBasisLot {
        CostBasisLot { sats, basis }
    }
    #[test]
    fn buy_then_value_shows_the_cost_and_gain_inputs() {
        let mut queue = VecDeque::new();
        fifo_acquire(&mut queue, 50_000_000, Some(20_000.0));
        let summary = summarize_buckets(
            "USD".to_string(),
            50_000_000,
            &[(queue.into_iter().collect(), 50_000_000)],
            Vec::new(),
        );
        assert_eq!(summary.priced_sats, 50_000_000);
        assert_eq!(summary.unpriced_sats, 0);
        assert_eq!(summary.cost_basis, 10_000.0);
        assert_eq!(summary.coverage_percent, Some(100.0));
        assert!(summary.warnings.is_empty());
        let market = 50_000_000_f64 / 100_000_000.0 * 60_000.0;
        assert_eq!(market - summary.cost_basis, 20_000.0);
    }
    #[test]
    fn fifo_sell_consumes_the_oldest_lot() {
        let mut queue = VecDeque::new();
        fifo_acquire(&mut queue, 100_000_000, Some(20_000.0));
        fifo_acquire(&mut queue, 100_000_000, Some(30_000.0));
        let consumed = fifo_dispose(&mut queue, 100_000_000, Some(60_000.0));
        assert_eq!(consumed, vec![lot(100_000_000, Some(20_000.0))]);
        assert_eq!(queue, VecDeque::from([lot(100_000_000, Some(30_000.0))]));
        let summary = summarize_buckets(
            "USD".to_string(),
            100_000_000,
            &[(queue.into_iter().collect(), 100_000_000)],
            Vec::new(),
        );
        assert_eq!(summary.cost_basis, 30_000.0);
        assert_eq!(60_000.0 - summary.cost_basis, 30_000.0);
    }
    #[test]
    fn linked_withdrawal_slices_keep_the_first_lot_basis_and_leave_the_rest() {
        let mut queue = VecDeque::new();
        fifo_acquire(&mut queue, 100_000_000, Some(20_000.0));
        fifo_acquire(&mut queue, 100_000_000, Some(30_000.0));
        let consumed = fifo_dispose(&mut queue, 25_000_000, Some(60_000.0));
        assert_eq!(consumed, vec![lot(25_000_000, Some(20_000.0))]);
        assert_eq!(
            queue,
            VecDeque::from([
                lot(75_000_000, Some(20_000.0)),
                lot(100_000_000, Some(30_000.0)),
            ])
        );
    }
    #[test]
    fn disposal_beyond_the_queue_creates_a_short_and_a_later_buy_covers_it() {
        let mut queue = VecDeque::new();
        fifo_acquire(&mut queue, 50_000_000, Some(20_000.0));
        let consumed = fifo_dispose(&mut queue, 100_000_000, Some(30_000.0));
        assert_eq!(consumed, vec![lot(50_000_000, Some(20_000.0))]);
        assert_eq!(queue, VecDeque::from([lot(-50_000_000, Some(30_000.0))]));
        fifo_acquire(&mut queue, 100_000_000, Some(25_000.0));
        assert_eq!(queue, VecDeque::from([lot(50_000_000, Some(25_000.0))]));
        let summary = summarize_buckets(
            "USD".to_string(),
            50_000_000,
            &[(queue.into_iter().collect(), 50_000_000)],
            Vec::new(),
        );
        assert_eq!(summary.cost_basis, 12_500.0);
        assert_eq!(summary.unpriced_sats, 0);
    }
    #[test]
    fn missing_price_counts_as_unpriced_and_balance_mismatch_is_warned() {
        let summary = summarize_buckets(
            "USD".to_string(),
            100_000_000,
            &[(
                vec![lot(80_000_000, None), lot(10_000_000, Some(40_000.0))],
                100_000_000,
            )],
            Vec::new(),
        );
        assert_eq!(summary.priced_sats, 10_000_000);
        assert_eq!(summary.unpriced_sats, 90_000_000);
        assert_eq!(summary.cost_basis, 4_000.0);
        assert_eq!(summary.coverage_percent, Some(10.0));
        assert_eq!(
            summary.warnings,
            vec![CostBasisWarning::BalanceMismatch { sats: 10_000_000 }]
        );
    }
    #[test]
    fn empty_holdings_report_zero_coverage_and_no_warnings() {
        let summary = summarize_buckets("USD".to_string(), 0, &[], Vec::new());
        assert_eq!(summary.holdings_sats, 0);
        assert_eq!(summary.cost_basis, 0.0);
        assert_eq!(summary.coverage_percent, None);
        assert!(summary.warnings.is_empty());
    }
    #[test]
    fn warning_copy_matches_the_visible_sentences() {
        assert_eq!(
            warning_message(&CostBasisWarning::RateLimited { count: 2 }),
            "2 addresses stopped on the mempool rate limit; their cost basis may be incomplete."
        );
        assert_eq!(
            warning_message(&CostBasisWarning::ApproximateLink { count: 1 }),
            "1 linked withdrawals use an approximate amount/date match."
        );
        assert_eq!(
            warning_message(&CostBasisWarning::MissingPrice { sats: 1_000 }),
            "1000 sats have no stored acquisition price and add to the gain at zero basis."
        );
        assert_eq!(
            warning_message(&CostBasisWarning::BalanceMismatch { sats: 5 }),
            "5 sats in the stored balance have no matching transaction history."
        );
    }
    #[test]
    fn multiple_buckets_sum_without_double_counting() {
        let summary = summarize_buckets(
            "EUR".to_string(),
            150_000_000,
            &[
                (vec![lot(100_000_000, Some(100.0))], 100_000_000),
                (vec![lot(50_000_000, Some(200.0))], 50_000_000),
            ],
            vec![CostBasisWarning::MissingPrice { sats: 5 }],
        );
        assert_eq!(summary.currency, "EUR");
        assert_eq!(summary.priced_sats, 150_000_000);
        assert_eq!(summary.cost_basis, 200.0);
        assert_eq!(summary.coverage_percent, Some(100.0));
        assert_eq!(
            summary.warnings,
            vec![CostBasisWarning::MissingPrice { sats: 5 }]
        );
    }
}
