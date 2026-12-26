//! KPI cards: the generic card with an optional details overlay plus the
//! balance card shared by the addresses and flow screens.
//!
//! The base card always shows the primary value and its title. Cards that
//! carry detail values (the default-currency equivalent and the ledger entry
//! count of the exchange ledger KPIs) render a help button in the top-right
//! corner. Hovering the help button previews the details, moving onto the
//! details overlay keeps the preview open, and clicking the help button pins
//! the overlay until it is clicked again. Pressing Escape dismisses an open
//! details overlay. Only the help button reveals the overlay, so moving the
//! pointer over the rest of the card does not change what is shown. Any card
//! may also carry its own warning messages, shown as a warning icon next to
//! the help button with a hover/focus/click tooltip.
use super::privacy::{PrivateValue, ProtectedText, TextPart};
use crate::components::format::{format_btc, format_fiat};
use crate::components::icon::{Icon, IconName};
use crate::domain::civil_time::format_day_month_datetime;
use crate::domain::cost_basis::AddressCostBasis;
use crate::domain::price::{sats_to_fiat, Price};
use dioxus::prelude::*;
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT_KPI_DETAILS_ID: AtomicU64 = AtomicU64::new(1);
fn next_kpi_details_id() -> String {
    format!(
        "kpi-details-{}",
        NEXT_KPI_DETAILS_ID.fetch_add(1, Ordering::Relaxed)
    )
}
/// One KPI card of a page header row.
#[component]
pub fn Kpi(
    title: String,
    value: Option<String>,
    #[props(default)] sensitive_value: bool,
    #[props(default)] secondary_value: Option<String>,
    #[props(default)] sensitive_secondary: bool,
    #[props(default)] supporting_value: Option<String>,
    #[props(default)] supporting_parts: Vec<TextPart>,
    #[props(default)] warnings: Vec<String>,
    #[props(default)] warning_parts: Vec<Vec<TextPart>>,
    #[props(default)] loading: bool,
    #[props(default)] value_class: String,
    #[props(default)] value_aria_label: String,
) -> Element {
    let primary = if loading {
        "…".to_string()
    } else {
        value.unwrap_or_else(|| "-".to_string())
    };
    let value_class_attr = if value_class.trim().is_empty() {
        "md3-kpi-value text-headline-small leading-headline-small text-on-surface".to_string()
    } else {
        format!(
            "md3-kpi-value text-headline-small leading-headline-small text-on-surface {}",
            value_class.trim()
        )
    };
    let has_details =
        secondary_value.is_some() || supporting_value.is_some() || !supporting_parts.is_empty();
    let has_warnings = !warnings.is_empty() || !warning_parts.is_empty();
    let primary_sensitive = sensitive_value && !loading && primary != "-";
    let mut details_open = use_signal(|| false);
    let mut help_hovered = use_signal(|| false);
    let mut details_hovered = use_signal(|| false);
    let mut warning_open = use_signal(|| false);
    let mut warning_hovered = use_signal(|| false);
    let listener_id = use_hook(next_kpi_details_id);
    let help_label = format!("KPI details for {title}");
    let warning_label = format!("KPI warnings for {title}");
    let details_visible = details_overlay_visible(
        has_details,
        details_open(),
        help_hovered(),
        details_hovered(),
    );
    use_effect(use_reactive((&details_visible,), {
        let listener_id = listener_id.clone();
        move |(visible,)| {
            if !visible {
                document::eval(&remove_details_escape_listener_script(&listener_id));
                return;
            }
            let listener_id = listener_id.clone();
            spawn(async move {
                let mut eval = document::eval(&details_escape_listener_script(&listener_id));
                while eval.recv::<bool>().await.is_ok() {
                    details_open.set(false);
                    help_hovered.set(false);
                    details_hovered.set(false);
                }
            });
        }
    }));
    use_drop({
        let listener_id = listener_id.clone();
        move || {
            document::eval(&remove_details_escape_listener_script(&listener_id));
        }
    });
    let warning_visible = has_warnings && (warning_open() || warning_hovered());
    let warning_tooltip_class = if warning_visible {
        "md3-tooltip md3-kpi-tooltip md3-tooltip-open"
    } else {
        "md3-tooltip md3-kpi-tooltip"
    };
    rsx! {
        section { class: if details_visible { "md3-card md3-card-elevated md3-kpi md3-kpi-details-open" } else { "md3-card md3-card-elevated md3-kpi" },
            span {
                class: "{value_class_attr}",
                aria_label: (!value_aria_label.is_empty()).then_some(value_aria_label),
                if primary_sensitive {
                    PrivateValue { text: primary }
                } else {
                "{primary}"
            }
            }
            span { class: "md3-kpi-title text-title-small leading-title-small text-on-surface-variant",
                "{title}"
            }
            if has_warnings || has_details {
                div { class: "md3-kpi-actions",
                    if has_warnings {
                        button {
                            r#type: "button",
                            class: "md3-kpi-warning",
                            aria_label: "{warning_label}",
                            aria_expanded: warning_open().to_string(),
                            onmouseenter: move |_| warning_hovered.set(true),
                            onmouseleave: move |_| warning_hovered.set(false),
                            onfocus: move |_| warning_hovered.set(true),
                            onblur: move |_| {
                                warning_hovered.set(false);
                                warning_open.set(false);
                            },
                            onclick: move |_| {
                                if warning_open() {
                                    warning_open.set(false);
                                    warning_hovered.set(false);
                                } else {
                                    warning_open.set(true);
                                }
                            },
                            span {
                                class: "md3-icon-warning",
                                role: "img",
                                aria_label: "Warning",
                                Icon { name: IconName::Warning, size: 20 }
                            }
                            div {
                                class: "{warning_tooltip_class}",
                                role: "tooltip",
                                onclick: move |event| event.stop_propagation(),
                                for message in warnings.iter() {
                                    span { class: "md3-tooltip-row text-body-small",
                                        "{message}"
                                    }
                                }
                                for parts in warning_parts.iter() {
                                    span { class: "md3-tooltip-row text-body-small",
                                        ProtectedText {
                                            parts: parts.clone(),
                                            revealable: false,
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if has_details {
                        button {
                            r#type: "button",
                            class: "md3-kpi-help",
                            aria_label: "{help_label}",
                            aria_expanded: details_open().to_string(),
                            onmouseenter: move |_| help_hovered.set(true),
                            onmouseleave: move | _ |
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        help_hovered.set(false),
                            onclick: move |_| {
                                if details_open() {
                                    details_open.set(false);
                                    help_hovered.set(false);
                                    details_hovered.set(false);
                                } else {
                                    details_open.set(true);
                                }
                            },
                            "?"
                        }
                    }
                }
            }
            if has_details {
                div {
                    class: "md3-kpi-details",
                    onmouseenter: move |_| details_hovered.set(true),
                    onmouseleave: move |_| details_hovered.set(false),
                    if let Some(secondary) = &secondary_value {
                        div { class: "md3-kpi-detail-row",
                            span { class: "md3-kpi-detail-value",
                                if sensitive_secondary && secondary != "-" {
                                    PrivateValue { text: secondary.clone() }
                                } else {
                                    "{secondary}"
                                }
                            }
                        }
                    }
                    if !supporting_parts.is_empty() {
                        div { class: "md3-kpi-detail-row",
                            span { class: "md3-kpi-detail-value md3-kpi-detail-value-supporting",
                                ProtectedText { parts: supporting_parts }
                        }
                    }
                    } else if let Some(supporting) = &supporting_value {
                        div { class: "md3-kpi-detail-row",
                            span { class: "md3-kpi-detail-value md3-kpi-detail-value-supporting",
                                "{supporting}"
                            }
                        }
                    }
                }
            }
        }
    }
}
fn details_overlay_visible(
    has_details: bool,
    details_open: bool,
    help_hovered: bool,
    details_hovered: bool,
) -> bool {
    has_details && (details_open || help_hovered || details_hovered)
}
fn details_escape_listener_script(listener_id: &str) -> String {
    let listener_id = serde_json::to_string(listener_id).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"
(async () => {{
  const id = {listener_id};
  const registry = (globalThis.__addressExplorerKpiDetails ||= {{ entries: {{}} }});
  const previous = registry.entries[id];
  if (previous) {{
    document.removeEventListener("keydown", previous.listener);
    previous.finish();
  }}
  let finish;
  const closed = new Promise((resolve) => {{ finish = resolve; }});
  const listener = (event) => {{
    if (event.key !== "Escape" || event.defaultPrevented) return;
    const target = event.target;
    if (
      target instanceof Element &&
      target.closest("input, textarea, select, [contenteditable='true'], [role='dialog']")
    ) {{
      return;
    }}
    dioxus.send(true);
  }};
  registry.entries[id] = {{ listener, finish }};
  document.addEventListener("keydown", listener);
  await closed;
}})();
"#,
    )
}
fn remove_details_escape_listener_script(listener_id: &str) -> String {
    let listener_id = serde_json::to_string(listener_id).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"
(() => {{
  const registry = globalThis.__addressExplorerKpiDetails;
  const entry = registry?.entries?.[{listener_id}];
  if (!entry) return;
  document.removeEventListener("keydown", entry.listener);
  entry.finish();
  delete registry.entries[{listener_id}];
}})();
"#,
    )
}
/// Balance card of the addresses and flow screens.
///
/// The BTC balance is the primary value and the default-currency equivalent
/// lives in the details overlay, the same way the exchange amount cards show
/// their fiat values. This keeps the fiat balance from needing a card of its
/// own. The overlay also names the price close time, so an old stored price
/// used while the price sources are unreachable is visible at a glance.
#[component]
pub fn BalanceKpi(
    #[props(default)] balance_sats: Option<i64>,
    #[props(default)] latest_price: Option<f64>,
    #[props(default)] latest_price_time: Option<i64>,
    #[props(default)] currency: String,
    #[props(default)] warnings: Vec<String>,
    #[props(default)] loading: bool,
) -> Element {
    let (value, secondary_value, _) =
        balance_values(balance_sats, latest_price, latest_price_time, &currency);
    let supporting_parts =
        balance_supporting_parts(balance_sats, latest_price, latest_price_time, &currency);
    rsx! {
        Kpi {
            title: "Balance".to_string(),
            value,
            sensitive_value: true,
            secondary_value,
            sensitive_secondary: true,
            supporting_parts,
            warnings,
            loading,
        }
    }
}
/// Primary and detail values of the balance card. A missing latest price keeps
/// the details available and renders `-`, matching the unavailable state the
/// separate fiat card used to show; a missing balance hides the details.
fn balance_values(
    balance_sats: Option<i64>,
    latest_price: Option<f64>,
    latest_price_time: Option<i64>,
    currency: &str,
) -> (Option<String>, Option<String>, Option<String>) {
    match balance_sats {
        Some(sats) => (
            Some(format_btc(sats)),
            Some(
                latest_price
                    .map(|price| format_fiat(sats_to_fiat(sats, price), currency))
                    .unwrap_or_else(|| "-".to_string()),
            ),
            latest_price
                .zip(latest_price_time)
                .map(|(price, close_time)| {
                    format!(
                        "{}/BTC · as of {}",
                        format_fiat(price, currency),
                        format_day_month_datetime(close_time),
                    )
                }),
        ),
        None => (None, None, None),
    }
}
fn balance_supporting_parts(
    balance_sats: Option<i64>,
    latest_price: Option<f64>,
    latest_price_time: Option<i64>,
    currency: &str,
) -> Vec<TextPart> {
    if balance_sats.is_none() {
        return Vec::new();
    }
    latest_price
        .zip(latest_price_time)
        .map(|(price, close_time)| {
            vec![
                TextPart::private(format!("{}/BTC", format_fiat(price, currency))),
                TextPart::plain(format!(
                    " · as of {}",
                    format_day_month_datetime(close_time),
                )),
            ]
        })
        .unwrap_or_default()
}
/// Unrealized gain/loss card of the addresses page.
#[component]
pub fn UnrealizedKpi(
    cost_basis: Resource<Result<AddressCostBasis, String>>,
    latest_price: Resource<Option<Price>>,
    #[props(default)] price_ready: bool,
    #[props(default)] currency: String,
    #[props(default)] warnings: Vec<String>,
    #[props(default)] warning_parts: Vec<Vec<TextPart>>,
) -> Element {
    let cost_state = cost_basis();
    let latest_state = latest_price();
    let loading = cost_state.is_none() || (matches!(&cost_state, Some(Ok(_))) && !price_ready);
    let (primary, _secondary, supporting, tone) = gain_values(
        cost_state.clone(),
        latest_state.clone(),
        price_ready,
        &currency,
    );
    let aria_label = match (&cost_state, &primary, tone) {
        (Some(Ok(cost)), Some(amount), _) if amount != "-" => {
            let kind = if tone == "text-error" { "loss" } else { "gain" };
            let coverage = cost.coverage_percent.unwrap_or(100.0);
            format!("Unrealized {kind} {amount}, {coverage:.1}% priced coverage")
        }
        _ => String::new(),
    };
    let supporting_parts = supporting
        .as_deref()
        .map(cost_basis_supporting_parts)
        .unwrap_or_default();
    rsx! {
        Kpi {
            title: format!("Unrealized gain/loss ({currency})"),
            value: primary,
            sensitive_value: true,
            secondary_value: None,
            supporting_parts,
            warnings,
            warning_parts,
            loading,
            value_class: tone.to_string(),
            value_aria_label: aria_label,
        }
    }
}
/// Split the supporting line so only the cost-basis amount is private while
/// the label and price timestamp remain readable.
fn cost_basis_supporting_parts(text: &str) -> Vec<TextPart> {
    let Some(rest) = text.strip_prefix("Cost basis ") else {
        return vec![TextPart::plain(text)];
    };
    if rest.starts_with("unavailable") {
        return vec![TextPart::plain(text)];
    }
    match rest.split_once(" · price as of ") {
        Some((amount, date)) => vec![
            TextPart::plain("Cost basis "),
            TextPart::private(amount),
            TextPart::plain(format!(" · price as of {date}")),
        ],
        None => vec![TextPart::plain("Cost basis "), TextPart::private(rest)],
    }
}
/// Primary, market-value, supporting text, and tone of the unrealized
/// gain/loss card. A pending cost-basis resource or an unready latest price
/// renders the loading placeholder; an endpoint failure shows its error and a
/// missing latest price keeps the cost basis visible.
pub(crate) fn gain_values(
    cost_basis: Option<Result<AddressCostBasis, String>>,
    latest_price: Option<Option<Price>>,
    price_ready: bool,
    currency: &str,
) -> (Option<String>, Option<String>, Option<String>, &'static str) {
    let state = match cost_basis {
        None => return (None, None, None, ""),
        Some(Ok(cost)) => {
            if !price_ready {
                return (None, None, None, "");
            }
            Ok(cost)
        }
        Some(Err(error)) => Err(error),
    };
    match state {
        Err(error) => (
            Some("-".to_string()),
            None,
            Some(format!("Cost basis unavailable: {error}")),
            "",
        ),
        Ok(cost) => {
            let supporting_base = format!("Cost basis {}", format_fiat(cost.cost_basis, currency));
            match latest_price.flatten() {
                None => (
                    Some("-".to_string()),
                    Some("-".to_string()),
                    Some(supporting_base),
                    "",
                ),
                Some(price) => {
                    let market = sats_to_fiat(cost.holdings_sats, price.close);
                    if !market.is_finite() || !cost.cost_basis.is_finite() {
                        return (
                            Some("-".to_string()),
                            Some("-".to_string()),
                            Some(supporting_base),
                            "",
                        );
                    }
                    let gain = market - cost.cost_basis;
                    let percent = if cost.cost_basis == 0.0 {
                        None
                    } else {
                        Some(gain / cost.cost_basis.abs() * 100.0)
                    };
                    let primary = if gain >= 0.0 {
                        format!("+{}", format_fiat(gain, currency))
                    } else {
                        format_fiat(gain, currency)
                    };
                    let tone = if gain >= 0.0 {
                        "text-tertiary"
                    } else {
                        "text-error"
                    };
                    let secondary = Some(format_fiat(market, currency));
                    let supporting = Some(format!(
                        "{supporting_base} · price as of {}",
                        format_day_month_datetime(price.close_time)
                    ));
                    let _ = percent;
                    (Some(primary), secondary, supporting, tone)
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{
        balance_supporting_parts, balance_values, cost_basis_supporting_parts,
        details_overlay_visible, gain_values,
    };
    use crate::components::privacy::TextPart;
    use crate::domain::civil_time::epoch_seconds;
    use crate::domain::cost_basis::AddressCostBasis;
    use crate::domain::price::Price;
    const CLOSE_TIME: i64 = epoch_seconds(2026, 6, 15, 23, 29, 59);
    fn cost_basis(
        holdings_sats: i64,
        cost_basis: f64,
        coverage: Option<f64>,
        unpriced: i64,
    ) -> AddressCostBasis {
        AddressCostBasis {
            currency: "USD".to_string(),
            holdings_sats,
            priced_sats: holdings_sats.saturating_sub(unpriced),
            unpriced_sats: unpriced,
            cost_basis,
            coverage_percent: coverage,
            warnings: Vec::new(),
        }
    }
    fn price(close: f64) -> Price {
        Price {
            symbol: "USD".to_string(),
            close_time: CLOSE_TIME,
            close,
        }
    }
    #[test]
    fn details_overlay_visibility_tracks_open_and_both_hover_targets() {
        assert!(details_overlay_visible(true, true, false, false));
        assert!(details_overlay_visible(true, false, true, false));
        assert!(details_overlay_visible(true, false, false, true));
        assert!(details_overlay_visible(true, true, true, true));
        assert!(!details_overlay_visible(true, false, false, false));
        assert!(!details_overlay_visible(false, true, true, true));
    }
    #[test]
    fn balance_values_show_btc_and_the_default_currency_value() {
        assert_eq!(
            balance_values(Some(100_000_000), Some(60_000.0), Some(CLOSE_TIME), "USD"),
            (
                Some("1 ₿".to_string()),
                Some("$60,000.00".to_string()),
                Some("$60,000.00/BTC · as of 15 Jun. 2026 at 23:29".to_string()),
            ),
        );
        assert_eq!(
            balance_values(Some(100_000_000), Some(60_000.0), Some(CLOSE_TIME), "EUR"),
            (
                Some("1 ₿".to_string()),
                Some("60,000.00 EUR".to_string()),
                Some("60,000.00 EUR/BTC · as of 15 Jun. 2026 at 23:29".to_string()),
            ),
        );
    }
    #[test]
    fn balance_values_report_an_unavailable_fiat_value_as_a_dash() {
        assert_eq!(
            balance_values(Some(100_000_000), None, None, "USD"),
            (Some("1 ₿".to_string()), Some("-".to_string()), None),
        );
    }
    #[test]
    fn balance_values_hide_details_without_a_balance() {
        assert_eq!(
            balance_values(None, Some(60_000.0), Some(CLOSE_TIME), "USD"),
            (None, None, None),
        );
    }
    #[test]
    fn gain_values_show_positive_zero_and_negative_gains_with_coverage() {
        let positive = gain_values(
            Some(Ok(cost_basis(100_000_000, 10.0, Some(100.0), 0))),
            Some(Some(price(20.0))),
            true,
            "USD",
        );
        assert_eq!(positive.0.as_deref(), Some("+$10.00"));
        assert_eq!(positive.1.as_deref(), Some("$20.00"));
        assert_eq!(
            positive.2.as_deref(),
            Some("Cost basis $10.00 · price as of 15 Jun. 2026 at 23:29")
        );
        assert_eq!(positive.3, "text-tertiary");
        let zero = gain_values(
            Some(Ok(cost_basis(100_000_000, 10.0, Some(100.0), 0))),
            Some(Some(price(10.0))),
            true,
            "USD",
        );
        assert_eq!(zero.0.as_deref(), Some("+$0.00"));
        assert_eq!(zero.3, "text-tertiary");
        let negative = gain_values(
            Some(Ok(cost_basis(100_000_000, 10.0, Some(100.0), 0))),
            Some(Some(price(5.0))),
            true,
            "USD",
        );
        assert_eq!(negative.0.as_deref(), Some("-$5.00"));
        assert_eq!(negative.3, "text-error");
    }
    #[test]
    fn gain_values_render_loading_error_and_missing_price_states() {
        assert_eq!(
            gain_values(None, None, false, "USD"),
            (None, None, None, "")
        );
        assert_eq!(
            gain_values(
                Some(Ok(cost_basis(100_000_000, 10.0, Some(100.0), 0))),
                None,
                false,
                "USD",
            ),
            (None, None, None, "")
        );
        let error = gain_values(
            Some(Err("endpoint down".to_string())),
            Some(Some(price(20.0))),
            true,
            "USD",
        );
        assert_eq!(error.0.as_deref(), Some("-"));
        assert!(error
            .2
            .as_deref()
            .is_some_and(|text| text.contains("endpoint down")));
        let missing_price = gain_values(
            Some(Ok(cost_basis(100_000_000, 10.0, Some(100.0), 0))),
            Some(None),
            true,
            "USD",
        );
        assert_eq!(missing_price.0.as_deref(), Some("-"));
        assert_eq!(missing_price.1.as_deref(), Some("-"));
        assert_eq!(missing_price.2.as_deref(), Some("Cost basis $10.00"));
        assert_eq!(missing_price.3, "");
    }
    #[test]
    fn balance_supporting_parts_keep_the_timestamp_plain() {
        assert_eq!(
            balance_supporting_parts(Some(100_000_000), Some(60_000.0), Some(CLOSE_TIME), "USD"),
            vec![
                TextPart::private("$60,000.00/BTC"),
                TextPart::plain(" · as of 15 Jun. 2026 at 23:29"),
            ]
        );
        assert!(balance_supporting_parts(None, Some(60_000.0), Some(CLOSE_TIME), "USD").is_empty());
    }
    #[test]
    fn cost_basis_supporting_parts_blur_only_the_amount() {
        assert_eq!(
            cost_basis_supporting_parts("Cost basis $10.00 · price as of 15 Jun. 2026 at 23:29"),
            vec![
                TextPart::plain("Cost basis "),
                TextPart::private("$10.00"),
                TextPart::plain(" · price as of 15 Jun. 2026 at 23:29"),
            ]
        );
        assert_eq!(
            cost_basis_supporting_parts("Cost basis unavailable: endpoint down"),
            vec![TextPart::plain("Cost basis unavailable: endpoint down")]
        );
    }
    #[test]
    fn gain_values_show_only_the_cost_basis_and_formatted_price_date() {
        let unpriced = gain_values(
            Some(Ok(cost_basis(100_000_000, 5.0, Some(50.0), 50_000_000))),
            Some(Some(price(20.0))),
            true,
            "EUR",
        );
        assert_eq!(unpriced.0.as_deref(), Some("+15.00 EUR"));
        assert_eq!(unpriced.1.as_deref(), Some("20.00 EUR"));
        assert_eq!(
            unpriced.2.as_deref(),
            Some("Cost basis 5.00 EUR · price as of 15 Jun. 2026 at 23:29")
        );
    }
}
