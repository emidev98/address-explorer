use crate::api::addresses::{
    address_cost_basis_api, addresses_overview_api, delete_addresses_api, validate_address_api,
};
use crate::api::prices::{price_series_api, sync_prices_api};
use crate::api::settings::save_addresses_chart_view_api;
use crate::api::transactions::{sync_address_transactions_api, sync_addresses_transactions_api};
use crate::components::format::{format_address, format_btc, format_fiat};
use crate::components::{
    default_price_range, import_result_toast, read_clipboard_text, sync_outcome, use_fiat_currency,
    use_interface_settings, use_latest_price, use_table_page_size, use_table_selection,
    use_table_state, use_toast, write_clipboard_text, AddressEditData, BadgeSize, BalanceKpi,
    ConfirmDialog, HoldingSlice, HoldingsDistributionChart, Icon, IconName, ImportAddressDialog,
    ImportAddressDialogMode, Kpi, PageHeader, PriceTrendChart, PrivateValue, ProviderBadge,
    SortableHeader, TablePagination, TableSelection, TableSelectionCell, TableSelectionHeader,
    TextPart, Toast, ToastKind, UnrealizedKpi,
};
use crate::domain::address::{
    AddressActivityDetail, AddressBulkTarget, AddressImportResult, AddressOverview,
    AddressOverviewItem, AddressOverviewQuery, AddressScope, AddressScopeFilter, StoredAddress,
};
use crate::domain::civil_time::{
    format_datetime, format_day_month_datetime, now_epoch_seconds, start_of_day,
};
use crate::domain::cost_basis::{AddressCostBasis, AddressCostBasisQuery, CostBasisWarning};
use crate::domain::interface_settings::{AddressesChartView, InterfaceSettings};
use crate::domain::price::{sats_to_fiat, Price, PriceSeries, SyncGranularity};
use crate::domain::table::{SortDirection, TableId};
use crate::domain::transaction::{TransactionSyncBatchSummary, TransactionSyncSummary};
use dioxus::prelude::*;
use std::collections::BTreeMap;
/// Per-address transaction sync state shown in the addresses table actions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct SyncState {
    loading: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
enum AddressDeleteTarget {
    Selection(Vec<String>),
    All {
        scope: AddressScopeFilter,
        count: u64,
    },
}
impl AddressDeleteTarget {
    fn into_bulk_target(self) -> AddressBulkTarget {
        match self {
            Self::Selection(addresses) => AddressBulkTarget::Selection { addresses },
            Self::All { scope, .. } => AddressBulkTarget::All { scope },
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingAddressDelete {
    target: AddressDeleteTarget,
    bulk: bool,
}
/// Replace only the Addresses chart view so optimistic updates and rollbacks
/// never clobber unrelated preference changes made while a save is in flight.
fn with_addresses_chart_view(
    mut settings: InterfaceSettings,
    view: AddressesChartView,
) -> InterfaceSettings {
    settings.addresses_chart_view = view;
    settings
}
/// Active-state class suffix and matching `aria-hidden` value for one stacked
/// chart layer, keeping the inactive layer mounted for the swap while removing
/// it from assistive technology.
fn chart_swap_layer(active: bool) -> (&'static str, &'static str) {
    if active {
        ("md3-chart-swap-active", "false")
    } else {
        ("", "true")
    }
}
/// Fiat value shown only through the Balance tooltip; without a price the
/// cell stays plain text instead of offering an empty tooltip.
fn balance_price_tooltip(
    spendable_balance_sats: i64,
    latest_price: Option<f64>,
    currency: &str,
) -> Option<String> {
    latest_price.map(|price| format_fiat(sats_to_fiat(spendable_balance_sats, price), currency))
}
/// Split a cost-basis warning so only satoshi amounts are private while counts
/// and explanatory copy stay readable.
fn cost_basis_warning_parts(warning: &CostBasisWarning) -> Vec<TextPart> {
    match warning {
        CostBasisWarning::RateLimited { count } => vec![TextPart::plain(format!(
            "{count} addresses stopped on the mempool rate limit; their cost basis may be incomplete."
        ))],
        CostBasisWarning::ApproximateLink { count } => vec![TextPart::plain(format!(
            "{count} linked withdrawals use an approximate amount/date match."
        ))],
        CostBasisWarning::MissingPrice { sats } => vec![
            TextPart::private(format!("{sats} sats")),
            TextPart::plain(
                " have no stored acquisition price and add to the gain at zero basis.",
            ),
        ],
        CostBasisWarning::BalanceMismatch { sats } => vec![
            TextPart::private(format!("{sats} sats")),
            TextPart::plain(" in the stored balance have no matching transaction history."),
        ],
    }
}
/// Addresses screen: KPIs, the holdings distribution treemap, and the
/// addresses table, replicating the UTXO Utils Addresses page on this
/// application's data.
#[component]
pub fn Addresses() -> Element {
    let mut toast = use_toast();
    let mut show_import_dialog = use_signal(|| false);
    let mut edit_target = use_signal(|| Option::<AddressOverviewItem>::None);
    let mut clipboard_text = use_signal(|| Option::<String>::None);
    let mut addresses_to_remove = use_signal(|| Option::<PendingAddressDelete>::None);
    let sync_states = use_signal(BTreeMap::<String, SyncState>::new);
    let bulk_sync_loading = use_signal(|| false);
    let mut selection = use_table_selection::<String>();
    let mut table = use_table_state(SortDirection::default());
    let page_size = use_table_page_size(TableId::Addresses);
    let mut scope_filter = use_signal(AddressScopeFilter::default);
    let mut chart_view_saving = use_signal(|| false);
    let mut activity_window = use_signal(|| (0_i64, 0_i64));
    let interface_settings = use_interface_settings();
    let confirm_destructive = interface_settings.get().confirm_destructive_actions;
    let fiat = use_fiat_currency();
    let mut overview = use_resource(move || async move {
        addresses_overview_api(AddressOverviewQuery {
            table: table.query(page_size.get().rows()),
            scope: scope_filter(),
            include_activity: interface_settings.get().addresses_chart_view
                == AddressesChartView::Activity,
        })
        .await
        .map_err(|err| err.to_string())
    });
    let latest_price_resource = use_latest_price();
    let mut cost_basis = use_resource(move || {
        let scope = scope_filter();
        let currency = fiat.code();
        async move {
            address_cost_basis_api(AddressCostBasisQuery { scope, currency })
                .await
                .map_err(|err| err.to_string())
        }
    });
    use_effect(move || {
        if interface_settings.get().addresses_chart_view != AddressesChartView::Activity {
            return;
        }
        let window = match overview() {
            Some(Ok(data)) => data
                .activity
                .as_ref()
                .map(|activity| (activity.window_start, activity.window_end)),
            _ => None,
        };
        if let Some(window) = window {
            activity_window.set(window);
        }
    });
    use_effect(move || {
        if let Some(Ok(data)) = overview() {
            if data.page.items.is_empty() && table.page() > 0 {
                table.page.set(table.page() - 1);
            }
        }
    });
    let overview_state = overview();
    let loading = overview_state.is_none();
    let overview_ready = matches!(&overview_state, Some(Ok(_)));
    let symbol = fiat.code();
    let tooltip_symbol = symbol.clone();
    let symbol_for_series = symbol.clone();
    let price_series = use_resource(move || {
        let open = interface_settings.get().addresses_chart_view == AddressesChartView::Activity;
        let (from_time, to_time) = activity_window();
        let symbol = symbol_for_series.clone();
        async move {
            if !open || from_time <= 0 || to_time <= from_time {
                return Ok(None);
            }
            price_series_api(symbol, from_time, to_time)
                .await
                .map_err(|err| err.to_string())
        }
    });
    let latest_price_ready = latest_price_resource().is_some();
    let latest_price = latest_price_resource().flatten();
    let latest_value = latest_price.as_ref().map(|price| price.close);
    let latest_price_time = latest_price.as_ref().map(|price| price.close_time);
    let cost_basis_warning_parts = match cost_basis() {
        Some(Ok(data)) => data
            .warnings
            .iter()
            .map(cost_basis_warning_parts)
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    let stale_price = latest_price_ready
        && latest_price_time
            .is_none_or(|close_time| close_time < start_of_day(now_epoch_seconds()));
    let activity_open =
        interface_settings.get().addresses_chart_view == AddressesChartView::Activity;
    let swap_label = interface_settings.get().addresses_chart_view.swap_label();
    let activity = match &overview_state {
        Some(Ok(data)) => data.activity.clone(),
        _ => None,
    };
    let activity_title = format!("BTC price & transaction activity ({symbol})");
    let stale_message = match latest_price_time {
        Some(close_time) => format!(
            "The latest stored {symbol} price is from {} UTC. Sync prices to today to extend the chart.",
            format_datetime(close_time),
        ),
        None => format!(
            "No stored {symbol} price is available. Sync prices to today to extend the chart.",
        ),
    };
    let empty_message = format!("No {} balances", scope_filter().empty_noun());
    let tx_kpi_title = if scope_filter() == AddressScopeFilter::Exchanges {
        "Deposits & Withdrawals"
    } else {
        "Transactions"
    };
    let kpi_values: [Option<String>; 2] = match &overview_state {
        Some(Ok(data)) => [
            Some(data.address_count.to_string()),
            Some(data.tx_count.to_string()),
        ],
        _ => [None, None],
    };
    let balance_sats = match &overview_state {
        Some(Ok(data)) => Some(data.spendable_balance_sats),
        _ => None,
    };
    let listed_items: Vec<AddressOverviewItem> = match &overview_state {
        Some(Ok(data)) => data.items.clone(),
        _ => Vec::new(),
    };
    let table_items: Vec<AddressOverviewItem> = match &overview_state {
        Some(Ok(data)) => data.page.items.clone(),
        _ => Vec::new(),
    };
    let table_total = match &overview_state {
        Some(Ok(data)) => data.page.total,
        _ => 0,
    };
    let holdings: Vec<HoldingSlice> = listed_items
        .iter()
        .map(|item| HoldingSlice {
            label: item
                .description
                .clone()
                .unwrap_or_else(|| format_address(&item.address)),
            balance_sats: item.spendable_balance_sats,
        })
        .collect();
    let (holdings_header_suffix, holdings_header_aria_hidden) =
        chart_swap_layer(!activity_open && holdings.is_empty());
    let (activity_header_suffix, activity_header_aria_hidden) = chart_swap_layer(activity_open);
    let (holdings_pane_suffix, holdings_pane_aria_hidden) = chart_swap_layer(!activity_open);
    let (activity_pane_suffix, activity_pane_aria_hidden) = chart_swap_layer(activity_open);
    let page_ids = table_items
        .iter()
        .map(|item| item.address.clone())
        .collect::<Vec<_>>();
    let selected_snapshot = selection.snapshot();
    let selected_count = selection.len();
    let all_selected = selection.all_selected(&page_ids);
    let selectable_ids = page_ids.clone();
    let selected_syncing = {
        let states = sync_states.read();
        selected_snapshot
            .iter()
            .any(|address| states.get(address).is_some_and(|state| state.loading))
    };
    let sync_busy = bulk_sync_loading() || selected_syncing;
    let bulk_sync_action_label = if selected_count == 0 {
        "Sync all addresses".to_string()
    } else {
        format!(
            "Sync transactions for {selected_count} {}",
            if selected_count == 1 {
                "address"
            } else {
                "addresses"
            },
        )
    };
    let delete_action_label = if selected_count == 0 {
        "Delete all addresses".to_string()
    } else {
        format!(
            "Delete {selected_count} {}",
            if selected_count == 1 {
                "address"
            } else {
                "addresses"
            },
        )
    };
    let table_content = match &overview_state {
        Some(Ok(_)) => {
            rsx! {
                div { class: "md3-table-container",
                    table { class: "md3-table",
                        thead {
                            tr {
                                TableSelectionHeader {
                                    all_selected,
                                    indeterminate: selection
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            .some_selected(& page_ids) && ! all_selected,
                                    select_all_label: "Select all addresses on this page".to_string(),
                                    disabled: page_ids
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            .is_empty(),
                                    on_toggle_all: move |checked| {
                                        selection.set_many(&selectable_ids, checked);
                                    },
                                    div { class: "md3-table-actions",
                                        button {
                                            r#type: "button",
                                            class: "md3-icon-button",
                                            disabled: sync_busy,
                                            title: "{bulk_sync_action_label}",
                                            aria_label: "{bulk_sync_action_label}",
                                            onclick: move |_| {
                                                let target = if selection.is_empty() {
                                                    AddressBulkTarget::All {
                                                        scope: scope_filter(),
                                                    }
                                                } else {
                                                    AddressBulkTarget::Selection {
                                                        addresses: selection.selected_ids(),
                                                    }
                                                };
                                                start_bulk_transaction_sync(
                                                    sync_states,
                                                    bulk_sync_loading,
                                                    toast,
                                                    overview,
                                                    cost_basis,
                                                    selection,
                                                    target,
                                                );
                                            },
                                            if bulk_sync_loading() {
                                                "…"
                                            } else {
                                                Icon {
                                                    name: IconName::Sync,
                                                    size: 20,
                                                }
                                            }
                                        }
                                        button {
                                            r#type: "button",
                                            class: "md3-icon-button md3-icon-button-danger",
                                            disabled: sync_busy,
                                            title: "{delete_action_label}",
                                            aria_label: "{delete_action_label}",
                                            onclick: move |_| {
                                                let target = if selection.is_empty() {
                                                    AddressDeleteTarget::All {
                                                        scope: scope_filter(),
                                                        count: table_total,
                                                    }
                                                } else {
                                                    AddressDeleteTarget::Selection(
                                                        selection.selected_ids(),
                                                    )
                                                };
                                                start_address_delete(
                                                    toast,
                                                    addresses_to_remove,
                                                    overview,
                                                    cost_basis,
                                                    selection,
                                                    confirm_destructive,
                                                    target,
                                                    true,
                                                );
                                            },
                                            Icon {
                                                name: IconName::Delete,
                                                size: 20,
                                            }
                                        }
                                    }
                                }
                                SortableHeader {
                                    label: "Address"
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            .to_string(),
                                    active_direction: table.direction_for("address"),
                                    on_sort: move |_| {
                                        table.sort("address", SortDirection::Asc);
                                        selection.clear();
                                    },
                                }
                                SortableHeader {
                                    label: "Label".to_string(),
                                    active_direction: table.direction_for("label"),
                                    on_sort: move |_| {
                                        table.sort("label", SortDirection::Asc);
                                        selection.clear();
                                    },
                                }
                                th {
                                    div { class: "md3-table-scope-filter",
                                        span { "Scope" }
                                        div {
                                            class: "md3-chip-group",
                                            role: "group",
                                            aria_label: "Filter by address scope",
                                            for (filter, filter_label) in [
                                                (AddressScopeFilter::All, "All"),
                                                (AddressScopeFilter::Wallets, "Wallets"),
                                                (AddressScopeFilter::Exchanges, "Exchanges"),
                                            ]
                                            {
                                                button {
                                                    r#type: "button",
                                                    class: if scope_filter() == filter { "md3-chip md3-chip-selected" } else { "md3-chip" },
                                                    aria_pressed: (scope_filter() == filter).to_string(),
                                                    onclick: move |_| {
                                                        scope_filter.set(filter);
                                                        activity_window.set((0, 0));
                                                        table.reset_page();
                                                        selection.clear();
                                                    },
                                                    "{filter_label}"
                                                }
                                            }
                                        }
                                    }
                                }
                                SortableHeader {
                                    label: "Txs".to_string(),
                                    active_direction: table.direction_for("txs"),
                                    on_sort: move |_| {
                                        table.sort("txs", SortDirection::Desc);
                                        selection.clear();
                                    },
                                }
                                SortableHeader {
                                    label: "Balance".to_string(),
                                    active_direction: table.direction_for("balance"),
                                    on_sort: move |_| {
                                        table.sort("balance", SortDirection::Desc);
                                        selection.clear();
                                    },
                                }
                                SortableHeader {
                                    label: "First Transaction".to_string(),
                                    active_direction: table
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            .direction_for("first_tx"),
                                    on_sort: move |_| {
                                        table.sort("first_tx", SortDirection::Desc);
                                        selection.clear();
                                    },
                                }
                                SortableHeader {
                                    label: "Last Transaction".to_string(),
                                    active_direction: table
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            .direction_for("last_tx"),
                                    on_sort: move |_| {
                                        table.sort("last_tx", SortDirection::Desc);
                                        selection.clear();
                                    },
                                }
                            }
                        }
                        tbody {
                            if table_items.is_empty() {
                                tr {
                                    td {
                                        colspan: "9",
                                        class: "md3-table-empty text-body-medium",
                                        "{empty_message}"
                                    }
                                }
                            } else {
                                for (row_index, item) in table_items.iter().enumerate() {
                                    {
                                        let row = item.clone();
                                        let sync_address = row.address.clone();
                                        let delete_address = row.address.clone();
                                        let selection_address = row.address.clone();
                                        let row_selected = selected_snapshot.contains(&selection_address);
                                        let copy_target = row.address.clone();
                                        let short_address = format_address(&row.address);
                                        let label = row.description.clone().unwrap_or_else(|| "-".to_string());
                                        let balance = format_btc(row.spendable_balance_sats);
                                        let price_tooltip = balance_price_tooltip(
                                            row.spendable_balance_sats,
                                            latest_value,
                                            &symbol,
                                        );
                                        let tooltip_id = format!("address-balance-price-{row_index}");
                                        let first_tx = row
                                            .first_tx_time
                                            .map(format_day_month_datetime)
                                            .unwrap_or_else(|| "-".to_string());
                                        let last_tx = row
                                            .last_tx_time
                                            .map(format_day_month_datetime)
                                            .unwrap_or_else(|| "-".to_string());
                                        let sync_state = sync_states
                                            .read()
                                            .get(&sync_address)
                                            .cloned()
                                            .unwrap_or_default();
                                        let is_exchange = row.scope.is_exchange();
                                        let sync_title = sync_action_title(
                                            sync_state.loading,
                                            is_exchange,
                                            row.tx_index_rate_limited,
                                        );
                                        rsx! {
                                            tr { class: if row_selected { "md3-table-row-selected" } else { "" },
                                                TableSelectionCell {
                                                    checked: row_selected,
                                                    label: format!("Select {}", format_address(&
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            selection_address)),
                                                    on_change: move |checked| {
                                                        selection.set(selection_address.clone(), checked);
                                                    },
                                                }
                                                td {
                                                    div { class: "md3-table-actions",
                                                        if row.tx_index_rate_limited && !is_exchange {
                                                            span {
                                                                class: "md3-icon-warning",
                                                                title: "Transaction indexing stopped on the mempool rate limit. Sync again to resume from where it stopped.",
                                                                role: "img",
                                                                aria_label: "Transaction indexing incomplete",
                                                                Icon { name: IconName::Warning, size: 20 }
                                                            }
                                                        }
                                                        button {
                                                            r#type: "button",
                                                            class: "md3-icon-button",
                                                            title: "{sync_title}",
                                                            aria_label: "{sync_title}",
                                                            disabled: sync_state.loading,
                                                            onclick: move |_| {
                                                                start_transaction_sync(
                                                                    sync_states,
                                                                    toast,
                                                                    overview,
                                                                    cost_basis,
                                                                    sync_address.clone(),
                                                                    is_exchange,
                                                                    None,
                                                                )
                                                            },
                                                            if sync_state.loading {
                                                                "…"
                                                            } else {
                                                                Icon { name: IconName::Sync, size: 20 }
                                                            }
                                                        }
                                                        button {
                                                            r#type: "button",
                                                            class: "md3-icon-button md3-icon-button-danger",
                                                            title: "Remove address",
                                                            aria_label: "Remove address",
                                                            onclick: move |_| {
                                                                start_address_delete(
                                                                    toast,
                                                                    addresses_to_remove,
                                                                    overview,
                                                                    cost_basis,
                                                                    selection,
                                                                    confirm_destructive,
                                                                    AddressDeleteTarget::Selection(vec![
                                                                        delete_address.clone(),
                                                                    ]),
                                                                    false,
                                                                );
                                                            },
                                                            Icon { name: IconName::Delete, size: 20 }
                                                        }
                                                        button {
                                                            r#type: "button",
                                                            class: "md3-icon-button",
                                                            title: "Edit address",
                                                            aria_label: "Edit address",
                                                            onclick: move |_| {
                                                                edit_target.set(Some(row.clone()));
                                                                show_import_dialog.set(true);
                                                            },
                                                            Icon { name: IconName::Edit, size: 20 }
                                                        }
                                                    }
                                                }
                                                td {
                                                    button {
                                                        r#type: "button",
                                                        class: "md3-table-copy-address",
                                                        title: "Copy address",
                                                        aria_label: format!("Copy address {short_address}"),
                                                        onclick: move |_| {
                                                            copy_address(toast, copy_target.clone());
                                                        },
                                                        "{short_address}"
                                                    }
                                                }
                                                td { "{label}" }
                                                td { {scope_cell(&row.scope)} }
                                                td { "{row.confirmed_tx_count}" }
                                                td {
                                                    if let Some(price_tooltip) = price_tooltip {
                                                        div {
                                                            class: "md3-price-info",
                                                            tabindex: "0",
                                                            aria_describedby: "{tooltip_id}",
                                                            span {
                                                                PrivateValue { text: balance.clone() }
                                                            }
                                                            div {
                                                                id: "{tooltip_id}",
                                                                class: "md3-price-tooltip",
                                                                role: "tooltip",
                                                                PrivateValue {
                                                                    text: price_tooltip.clone(),
                                                                    revealable: false,
                                                                }
                                                            }
                                                        }
                                                    } else {
                                                        PrivateValue { text: balance }
                                                    }
                                                }
                                                td { "{first_tx}" }
                                                td { "{last_tx}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                TablePagination {
                    page: table.page(),
                    page_size: page_size.get(),
                    total: table_total,
                    on_page: move |next| {
                        table.page.set(next);
                    },
                    on_page_size: move |next| {
                        table.reset_page();
                        page_size.set(next);
                    },
                    page_size_disabled: page_size.saving(),
                }
            }
        }
        Some(Err(err)) => {
            rsx! {
                p { class: "text-body-medium text-on-surface-variant",
                    "Error loading addresses: {err}"
                }
            }
        }
        None => {
            rsx! {
                p { class: "text-body-medium text-on-surface-variant", "Loading addresses..." }
            }
        }
    };
    rsx! {
        section { id: "addresses", class: "md3-screen",
            PageHeader { title: "Addresses".to_string(),
                button {
                    r#type: "button",
                    class: "md3-button-filled",
                    onclick: move |_| {
                        edit_target.set(None);
                        show_import_dialog.set(true);
                        clipboard_text.set(None);
                        spawn(async move {
                            let Ok(text) = read_clipboard_text().await else {
                                return;
                            };
                            let candidate = text.trim().to_string();
                            if candidate.is_empty() {
                                return;
                            }
                            if let Ok(address) = validate_address_api(candidate).await {
                                clipboard_text.set(Some(address));
                            }
                        });
                    },
                    "Import Address"
                }
            }
            div { class: "md3-kpi-grid-four",
                Kpi {
                    title: "Addresses".to_string(),
                    value: kpi_values[0].clone(),
                    loading,
                }
                Kpi {
                    title: tx_kpi_title.to_string(),
                    value: kpi_values[1].clone(),
                    loading,
                }
                BalanceKpi {
                    balance_sats,
                    latest_price: latest_value,
                    latest_price_time,
                    currency: symbol.clone(),
                    loading,
                }
                UnrealizedKpi {
                    cost_basis,
                    latest_price: latest_price_resource,
                    price_ready: latest_price_ready,
                    currency: symbol.clone(),
                    warning_parts: cost_basis_warning_parts,
                }
            }
            if overview_ready {
                section { class: "md3-chart-card",
                    div { class: "md3-chart-header",
                        div { class: "md3-chart-swap-header",
                            div {
                                class: "md3-chart-swap-header-layer {holdings_header_suffix}",
                                aria_hidden: "{holdings_header_aria_hidden}",
                                h3 { class: "text-title-medium leading-title-medium text-on-surface",
                                    "Aggregated coins by address"
                                }
                            }
                            div {
                                class: "md3-chart-swap-header-layer {activity_header_suffix}",
                                aria_hidden: "{activity_header_aria_hidden}",
                                h3 { class: "text-title-medium leading-title-medium text-on-surface",
                                    "{activity_title}"
                                }
                                p { class: "text-body-small text-on-surface-variant",
                                    "Line: stored BTC price. Markers: on-chain transactions and exchange purchases."
                                }
                            }
                        }
                        div {
                            class: "md3-table-actions",
                            style: "margin-inline-start: auto;",
                            if activity_open && stale_price {
                                div {
                                    class: "md3-price-info",
                                    tabindex: "0",
                                    aria_label: "Stored BTC price is stale",
                                    span {
                                        class: "md3-icon-warning",
                                        role: "img",
                                        aria_label: "Stored BTC price is stale",
                                        Icon { name: IconName::Warning, size: 20 }
                                    }
                                    div {
                                        class: "md3-price-tooltip",
                                        role: "tooltip",
                                        style: "inset-inline-start: auto; inset-inline-end: 0; top: calc(100% + 0.5rem); transform: none;",
                                        span { class: "text-body-small text-on-surface-variant",
                                            "{stale_message}"
                                        }
                                        button {
                                            r#type: "button",
                                            class: "md3-button-text",
                                            onclick: move |_| {
                                                start_price_sync(
                                                    toast,
                                                    latest_price_resource,
                                                    price_series,
                                                    cost_basis,
                                                    tooltip_symbol.clone(),
                                                )
                                            },
                                            "Sync prices"
                                        }
                                    }
                                }
                            }
                            button {
                                r#type: "button",
                                class: "md3-icon-button",
                                title: "{swap_label}",
                                aria_label: "BTC price and transaction activity chart",
                                aria_pressed: activity_open.to_string(),
                                disabled: *chart_view_saving.read(),
                                onclick: move |_| {
                                    let previous = interface_settings.get();
                                    let previous_view = previous.addresses_chart_view;
                                    let next_view = previous_view.toggled();
                                    if next_view == AddressesChartView::Activity {
                                        activity_window.set((0, 0));
                                    }
                                    interface_settings.set(with_addresses_chart_view(
                                        interface_settings.get(),
                                        next_view,
                                    ));
                                    chart_view_saving.set(true);
                                    spawn(async move {
                                        match save_addresses_chart_view_api(next_view).await {
                                            Ok(()) => {
                                                let current = interface_settings.get();
                                                if current.addresses_chart_view != next_view {
                                                    interface_settings.set(with_addresses_chart_view(
                                                        current, next_view,
                                                    ));
                                                }
                                            }
                                            Err(error) => {
                                                interface_settings.set(with_addresses_chart_view(
                                                    interface_settings.get(),
                                                    previous_view,
                                                ));
                                                toast
                                                    .error(
                                                        format!(
                                                            "Could not save the chart view: {error}. The chart stays on this view for now.",
                                                        ),
                                                    );
                                            }
                                        }
                                        chart_view_saving.set(false);
                                    });
                                },
                                Icon { name: IconName::Flow, size: 20 }
                            }
                        }
                    }
                    div { class: "md3-chart-body md3-chart-swap-body",
                        div {
                            class: "md3-chart-swap-pane {holdings_pane_suffix}",
                            aria_hidden: "{holdings_pane_aria_hidden}",
                            if holdings.is_empty() {
                                p { class: "text-body-medium text-on-surface-variant",
                                    "{empty_message}"
                                }
                            } else {
                                HoldingsDistributionChart {
                                    entries: holdings,
                                    aria_label: "Aggregated coins by address".to_string(),
                                }
                            }
                        }
                        div {
                            class: "md3-chart-swap-pane {activity_pane_suffix}",
                            aria_hidden: "{activity_pane_aria_hidden}",
                            match (activity.as_ref(), price_series()) {
                                (None, _) => rsx! {
                                    p { class: "text-body-medium text-on-surface-variant", "Loading activity chart..." }
                                },
                                (Some(_), None) => rsx! {
                                    p { class: "text-body-medium text-on-surface-variant", "Loading chart..." }
                                },
                                (Some(_), Some(Err(error))) => rsx! {
                                    p { class: "text-body-medium text-on-surface-variant", "Error loading the chart: {error}" }
                                },
                                (Some(_), Some(Ok(None))) => rsx! {
                                    p { class: "text-body-medium text-on-surface-variant",
                                        "No stored {symbol} prices yet. Use Sync prices to fill the chart."
                                    }
                                },
                                (Some(activity), Some(Ok(Some(series)))) => {
                                    let onchain_count = activity
                                        .points
                                        .iter()
                                        .filter(|point| {
                                            matches!(point.detail, AddressActivityDetail::OnChain { .. })
                                        })
                                        .count();
                                    let purchase_count = activity.points.len() - onchain_count;
                                    rsx! {
                                        if series.points.is_empty() {
                                            p { class: "text-body-medium text-on-surface-variant",
                                                "No stored {symbol} prices in this window."
                                            }
                                        } else {
                                            PriceTrendChart {
                                                points: series.points.clone(),
                                                markers: activity.points.clone(),
                                                window_start: activity.window_start,
                                                window_end: activity.window_end,
                                                symbol: symbol.clone(),
                                                aria_label: format!(
                                                    "BTC price and transaction activity: {onchain_count} on-chain transactions and {purchase_count} exchange purchases.",
                                                ),
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            { table_content
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            }
            if show_import_dialog() {
                ImportAddressDialog {
                    clipboard_text,
                    mode: edit_target()
                        .map(|item| {
                            ImportAddressDialogMode::Modify(AddressEditData {
                                address: item.address,
                                description: item.description,
                                scope: item.scope,
                            })
                        })
                        .unwrap_or_default(),
                    on_close: move |_| {
                        show_import_dialog.set(false);
                        edit_target.set(None);
                    },
                    on_imported: move |result: AddressImportResult| {
                        let (kind, message) = import_result_toast(&result);
                        toast.show(kind, message);
                        show_import_dialog.set(false);
                        edit_target.set(None);
                        overview.restart();
                        cost_basis.restart();
                    },
                    on_updated: move |updated: StoredAddress| {
                        let previous_exchange = edit_target()
                            .as_ref()
                            .and_then(|item| match &item.scope {
                                AddressScope::Exchange { id, .. } => Some(*id),
                                _ => None,
                            });
                        let history_cleared = updated.exchange_id.is_some()
                            && updated.exchange_id != previous_exchange;
                        show_import_dialog.set(false);
                        edit_target.set(None);
                        overview.restart();
                        cost_basis.restart();
                        if history_cleared {
                            let announcement = format!(
                                "Address {} updated; its indexed history was cleared.",
                                format_address(&updated.address),
                            );
                            start_transaction_sync(
                                sync_states,
                                toast,
                                overview,
                                cost_basis,
                                updated.address,
                                true,
                                Some(announcement),
                            );
                        } else {
                            toast
                                .success(
                                    format!("Address {} updated.", format_address(&updated.address)),
                                );
                        }
                    },
                }
            }
            if let Some(pending) = addresses_to_remove() {
                {
                    let target = pending.target;
                    let (title, message) = match &target {
                        AddressDeleteTarget::Selection(addresses) if addresses.len() == 1 => (
                            "Remove address".to_string(),
                            format!(
                                "Are you sure you want to remove {}?",
                                format_address(&addresses[0]),
                            ),
                        ),
                        AddressDeleteTarget::Selection(addresses) => (
                            "Remove addresses".to_string(),
                            format!(
                                "Remove {} selected addresses? Their stored transactions will also be removed. This cannot be undone.",
                                addresses.len(),
                            ),
                        ),
                        AddressDeleteTarget::All { count, .. } if *count == 1 => (
                            "Remove address".to_string(),
                            "Remove the address matching the current scope? Its stored transactions will also be removed. This cannot be undone.".to_string(),
                        ),
                        AddressDeleteTarget::All { count, .. } => (
                            "Remove addresses".to_string(),
                            format!(
                                "Remove all {count} addresses matching the current scope? Their stored transactions will also be removed. This cannot be undone.",
                            ),
                        ),
                    };
                    rsx! {
                        ConfirmDialog {
                            title,
                            message,
                            confirm_text: "Yes, remove".to_string(),
                            cancel_text: "Cancel".to_string(),
                            on_cancel: move |
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            _ | addresses_to_remove.set(None),
                            on_confirm: move |_| {
                                if let Some(pending) = addresses_to_remove() {
                                    remove_addresses(
                                        toast,
                                        selection,
                                        addresses_to_remove,
                                        overview,
                                        cost_basis,
                                        pending.target,
                                        pending.bulk,
                                    );
                                }
                            },
                        }
                    }
                }
            }
        }
    }
}
/// Scope cell: the provider's brand badge, its kind, and its catalog name,
/// or `-` for unclassified addresses.
fn scope_cell(scope: &AddressScope) -> Element {
    let (kind, name, color) = match scope {
        AddressScope::Exchange {
            name, brand_color, ..
        } => ("Exchange", name.clone(), brand_color.clone()),
        AddressScope::Wallet {
            name, brand_color, ..
        } => ("Wallet", name.clone(), brand_color.clone()),
        AddressScope::Unassigned => {
            return rsx! { "-" };
        }
    };
    match name {
        Some(label) => {
            rsx! {
                span { class: "md3-scope-cell",
                    ProviderBadge {
                        name: label.clone(),
                        color,
                        size: BadgeSize::Compact,
                    }
                    span { "{kind} · {label}" }
                }
            }
        }
        None => {
            rsx! {
                span { class: "md3-scope-cell",
                    ProviderBadge {
                        name: kind.to_string(),
                        color,
                        size: BadgeSize::Compact,
                    }
                    span { "{kind}" }
                }
            }
        }
    }
}
/// Open the removal confirmation for the given addresses, or delete them
/// immediately when the "Confirm destructive actions" setting is off.
#[allow(clippy::too_many_arguments)]
fn start_address_delete(
    toast: Toast,
    mut addresses_to_remove: Signal<Option<PendingAddressDelete>>,
    overview: Resource<Result<AddressOverview, String>>,
    cost_basis: Resource<Result<AddressCostBasis, String>>,
    selection: TableSelection<String>,
    confirm_destructive: bool,
    target: AddressDeleteTarget,
    bulk: bool,
) {
    let empty =
        matches!(&target, AddressDeleteTarget::Selection(addresses) if addresses.is_empty());
    if empty {
        return;
    }
    if confirm_destructive {
        addresses_to_remove.set(Some(PendingAddressDelete { target, bulk }));
    } else {
        remove_addresses(
            toast,
            selection,
            addresses_to_remove,
            overview,
            cost_basis,
            target,
            bulk,
        );
    }
}
/// Delete the selected addresses after confirmation and refresh the page.
///
/// The stored transactions of the addresses cascade away with them, so the
/// KPIs and the transaction columns update on the refresh.
fn remove_addresses(
    mut toast: Toast,
    mut selection: TableSelection<String>,
    mut addresses_to_remove: Signal<Option<PendingAddressDelete>>,
    mut overview: Resource<Result<AddressOverview, String>>,
    mut cost_basis: Resource<Result<AddressCostBasis, String>>,
    target: AddressDeleteTarget,
    bulk: bool,
) {
    let selected_addresses = match &target {
        AddressDeleteTarget::Selection(addresses) => addresses.clone(),
        AddressDeleteTarget::All { .. } => Vec::new(),
    };
    let count = selected_addresses.len();
    spawn(async move {
        let result = delete_addresses_api(target.into_bulk_target()).await;
        let succeeded = result.is_ok();
        match result {
            Ok(0) => toast.error("No addresses were found to remove."),
            Ok(_) if count == 1 => {
                toast.success(format!(
                    "Address {} removed successfully!",
                    format_address(&selected_addresses[0]),
                ));
            }
            Ok(deleted) => {
                toast.success(if deleted == 1 {
                    "1 address removed successfully!".to_string()
                } else {
                    format!("{deleted} addresses removed successfully!")
                });
            }
            Err(error) => {
                if count == 1 {
                    toast.error(format!(
                        "Could not remove address {}: {error}",
                        format_address(&selected_addresses[0]),
                    ));
                } else {
                    toast.error(format!("Could not remove the addresses: {error}"));
                }
            }
        }
        selection.finish_delete(succeeded, bulk, &selected_addresses);
        addresses_to_remove.set(None);
        overview.restart();
        cost_basis.restart();
    });
}
/// Copy one address to the clipboard and report the outcome in a toast.
fn copy_address(mut toast: Toast, address: String) {
    spawn(async move {
        match write_clipboard_text(&address).await {
            Ok(()) => {
                toast.success(format!(
                    "Address {} copied to clipboard!",
                    format_address(&address),
                ));
            }
            Err(error) => toast.error(format!("Could not copy the address: {error}")),
        }
    });
}
/// Button label of the row sync action.
///
/// Exchange rows always read as the reverse search, even if a legacy
/// interrupted-walk marker is still set: the server never resumes a mempool
/// walk for an exchange address.
fn sync_action_title(loading: bool, is_exchange: bool, rate_limited: bool) -> &'static str {
    if loading {
        "Syncing..."
    } else if is_exchange {
        "Find related transactions"
    } else if rate_limited {
        "Resume indexing (paused on the mempool rate limit)"
    } else {
        "Sync transactions"
    }
}
/// Start a sync and keep the row action disabled until the server operation
/// finishes; the outcome is reported in a toast.
///
/// Exchange addresses use the server's provider-wide reverse search; their
/// button labels and result messages describe that mode so the two sync
/// behaviors are not confused in the UI. An optional `announcement` prefixes
/// the result when the sync follows an edit that cleared the old history.
fn start_transaction_sync(
    mut sync_states: Signal<BTreeMap<String, SyncState>>,
    mut toast: Toast,
    mut overview: Resource<Result<AddressOverview, String>>,
    mut cost_basis: Resource<Result<AddressCostBasis, String>>,
    address: String,
    related_search: bool,
    announcement: Option<String>,
) {
    if sync_states
        .read()
        .get(&address)
        .is_some_and(|state| state.loading)
    {
        return;
    }
    sync_states
        .write()
        .insert(address.clone(), SyncState { loading: true });
    spawn(async move {
        match sync_address_transactions_api(address.clone()).await {
            Ok(summary) => {
                let (kind, message) = sync_summary_toast(&summary, related_search);
                toast.show(kind, announced(announcement.as_deref(), message));
            }
            Err(error) => {
                toast.error(announced(
                    announcement.as_deref(),
                    format!("Could not sync transactions: {error}"),
                ));
            }
        }
        sync_states
            .write()
            .insert(address, SyncState { loading: false });
        overview.restart();
        cost_basis.restart();
    });
}
/// Start the default price sync from the stale-price tooltip.
///
/// This is the request the Sync Prices dialog starts with its defaults: the
/// display currency, automatic granularity, and the full history through
/// today. Both price resources refresh whatever the outcome because the run
/// stores what it can; repeat clicks are safe because the endpoint never
/// overwrites existing rows.
fn start_price_sync(
    mut toast: Toast,
    mut latest_price: Resource<Option<Price>>,
    mut price_series: Resource<Result<Option<PriceSeries>, String>>,
    mut cost_basis: Resource<Result<AddressCostBasis, String>>,
    symbol: String,
) {
    let (from_day, to_day) = default_price_range();
    let requested_symbol = symbol.clone();
    spawn(async move {
        match sync_prices_api(
            requested_symbol,
            from_day.epoch_start(),
            to_day.epoch_end(),
            SyncGranularity::default(),
        )
        .await
        {
            Ok(summary) => {
                let (kind, message) = sync_outcome(&summary);
                toast.show(kind, message);
            }
            Err(error) => toast.error(format!("Could not sync the {symbol} prices: {error}")),
        }
        latest_price.restart();
        price_series.restart();
        cost_basis.restart();
    });
}
/// Prepend the context of an edit-triggered sync to its result message.
fn announced(announcement: Option<&str>, message: String) -> String {
    match announcement {
        Some(prefix) => format!("{prefix} {message}"),
        None => message,
    }
}
/// Sync the transaction histories of every checked address through one batch
/// request and report the aggregated outcome in a toast.
///
/// The checked rows are marked as loading for the duration so their row
/// actions reflect the running batch. The selection is kept when at least
/// one address failed — the endpoint is idempotent, so retrying the same
/// selection is safe — and cleared once the whole batch succeeds.
fn start_bulk_transaction_sync(
    mut sync_states: Signal<BTreeMap<String, SyncState>>,
    mut bulk_sync_loading: Signal<bool>,
    mut toast: Toast,
    mut overview: Resource<Result<AddressOverview, String>>,
    mut cost_basis: Resource<Result<AddressCostBasis, String>>,
    mut selection: TableSelection<String>,
    target: AddressBulkTarget,
) {
    if bulk_sync_loading() {
        return;
    }
    let selected_addresses = match &target {
        AddressBulkTarget::Selection { addresses } => {
            if addresses.is_empty() {
                toast.error("Select at least one address.");
                return;
            }
            addresses.clone()
        }
        AddressBulkTarget::All { .. } => Vec::new(),
    };
    let already_syncing = {
        let states = sync_states.read();
        selected_addresses
            .iter()
            .any(|address| states.get(address).is_some_and(|state| state.loading))
    };
    if already_syncing {
        toast.show(
            ToastKind::Info,
            "Wait for the running syncs to finish before syncing the selection.",
        );
        return;
    }
    bulk_sync_loading.set(true);
    {
        let mut states = sync_states.write();
        for address in &selected_addresses {
            states.insert(address.clone(), SyncState { loading: true });
        }
    }
    spawn(async move {
        let all_synced = match sync_addresses_transactions_api(target).await {
            Ok(summary) => {
                let (kind, message) = bulk_sync_summary_toast(&summary);
                toast.show(kind, message);
                summary.failed.is_empty()
            }
            Err(error) => {
                toast.error(format!("Could not sync the selected addresses: {error}"));
                false
            }
        };
        {
            let mut states = sync_states.write();
            for address in &selected_addresses {
                states.insert(address.clone(), SyncState { loading: false });
            }
        }
        bulk_sync_loading.set(false);
        if all_synced {
            selection.clear();
        }
        overview.restart();
        cost_basis.restart();
    });
}
/// Toast for a finished bulk sync: the aggregated totals of the addresses
/// that completed, followed by any rate-limited, truncated, or failed ones.
fn bulk_sync_summary_toast(summary: &TransactionSyncBatchSummary) -> (ToastKind, String) {
    let synced = summary.synced.len();
    let failed = summary.failed.len();
    if synced == 0 {
        let message = match summary.failed.first() {
            Some(failure) if failed == 1 => {
                format!(
                    "Could not sync {}: {}",
                    format_address(&failure.address),
                    failure.error,
                )
            }
            Some(failure) => {
                format!(
                    "Could not sync {failed} addresses. First error for {}: {}",
                    format_address(&failure.address),
                    failure.error,
                )
            }
            None => "No addresses were selected.".to_string(),
        };
        return (ToastKind::Error, message);
    }
    let mut message = format!(
        "Synced {synced} {}: {} transactions stored ({} new).",
        address_noun(synced),
        summary.stored(),
        summary.inserted(),
    );
    let rate_limited = summary.rate_limited_count();
    if rate_limited > 0 {
        message.push_str(&format!(
            " {rate_limited} {} paused on the mempool rate limit; sync again to resume.",
            address_noun(rate_limited),
        ));
    }
    let truncated = summary.truncated_count();
    if truncated > 0 {
        message.push_str(&format!(
            " {truncated} {} reached the page limit; more history may remain.",
            address_noun(truncated),
        ));
    }
    if let Some(failure) = summary.failed.first() {
        message.push_str(&format!(
            " {failed} {} failed ({}: {}).",
            address_noun(failed),
            format_address(&failure.address),
            failure.error,
        ));
    }
    let kind = if failed > 0 {
        ToastKind::Error
    } else if rate_limited > 0 {
        ToastKind::Info
    } else {
        ToastKind::Success
    };
    (kind, message)
}
/// `address` / `addresses` for the sync result messages.
fn address_noun(count: usize) -> &'static str {
    if count == 1 {
        "address"
    } else {
        "addresses"
    }
}
fn sync_summary_toast(
    summary: &TransactionSyncSummary,
    related_search: bool,
) -> (ToastKind, String) {
    if summary.rate_limited {
        return (
            ToastKind::Info,
            format!(
                "Indexing paused on the mempool rate limit after storing {} transactions. \
                 Sync again to resume from where it stopped.",
                summary.stored,
            ),
        );
    }
    let (kind, message) = if summary.fetched == 0 {
        let message = if related_search {
            "No related transactions found for this exchange yet. Make sure the other \
             stored addresses have been indexed first; related transactions appear once \
             their indexing covers shared transfers."
                .to_string()
        } else {
            "No transactions found.".to_string()
        };
        (ToastKind::Info, message)
    } else if summary.inserted == 0 {
        let message = if related_search {
            format!(
                "Already up to date: {} related transactions stored for this exchange.",
                summary.stored,
            )
        } else {
            format!(
                "Already up to date: {} transactions stored.",
                summary.stored
            )
        };
        (ToastKind::Success, message)
    } else {
        let message = if related_search {
            format!(
                "Stored {} related transactions for this exchange ({} new).",
                summary.stored, summary.inserted,
            )
        } else {
            format!(
                "Stored {} transactions ({} new).",
                summary.stored, summary.inserted
            )
        };
        (ToastKind::Success, message)
    };
    if summary.truncated {
        (
            kind,
            format!("{message} The page limit was reached; more history may remain."),
        )
    } else {
        (kind, message)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::interface_settings::NavigationPosition;
    use crate::domain::table::{TableId, TablePageSize};
    use crate::domain::transaction::TransactionSyncFailure;
    fn item(scope: AddressScope, spendable_balance_sats: i64) -> AddressOverviewItem {
        AddressOverviewItem {
            address: "bc1qtest".to_string(),
            description: None,
            address_type: None,
            spendable_balance_sats,
            confirmed_tx_count: 0,
            first_tx_time: None,
            last_tx_time: None,
            scope,
            tx_index_rate_limited: false,
        }
    }
    #[test]
    fn chart_view_updates_preserve_unrelated_interface_settings() {
        let mut settings = InterfaceSettings {
            navigation_position: NavigationPosition::Side,
            side_nav_collapsed: true,
            confirm_destructive_actions: false,
            ..InterfaceSettings::default()
        };
        settings
            .table_page_sizes
            .set(TableId::Addresses, TablePageSize::Fifty);
        let updated = with_addresses_chart_view(settings, AddressesChartView::Activity);
        assert_eq!(updated.addresses_chart_view, AddressesChartView::Activity);
        assert_eq!(updated.navigation_position, NavigationPosition::Side);
        assert!(updated.side_nav_collapsed);
        assert!(!updated.confirm_destructive_actions);
        assert_eq!(
            updated.table_page_sizes.get(TableId::Addresses),
            TablePageSize::Fifty
        );
        let restored = with_addresses_chart_view(updated, AddressesChartView::Holdings);
        assert_eq!(restored, settings);
    }
    #[test]
    fn chart_swap_layer_reports_active_class_and_aria_hidden() {
        assert_eq!(chart_swap_layer(true), ("md3-chart-swap-active", "false"));
        assert_eq!(chart_swap_layer(false), ("", "true"));
    }
    #[test]
    fn balance_price_tooltip_formats_the_balance_in_the_selected_currency() {
        assert_eq!(
            balance_price_tooltip(100_000_000, Some(66_000.0), "USD"),
            Some("$66,000.00".to_string())
        );
        assert_eq!(
            balance_price_tooltip(100_000_000, Some(66_000.0), "EUR"),
            Some("66,000.00 EUR".to_string())
        );
    }
    #[test]
    fn cost_basis_warnings_blur_only_satoshi_values() {
        assert_eq!(
            cost_basis_warning_parts(&CostBasisWarning::MissingPrice { sats: 1_500 }),
            vec![
                TextPart::private("1500 sats"),
                TextPart::plain(
                    " have no stored acquisition price and add to the gain at zero basis."
                ),
            ]
        );
        assert_eq!(
            cost_basis_warning_parts(&CostBasisWarning::RateLimited { count: 2 }),
            vec![TextPart::plain(
                "2 addresses stopped on the mempool rate limit; their cost basis may be incomplete."
            )]
        );
        assert_eq!(
            cost_basis_warning_parts(&CostBasisWarning::ApproximateLink { count: 1 }),
            vec![TextPart::plain(
                "1 linked withdrawals use an approximate amount/date match."
            )]
        );
        assert_eq!(
            cost_basis_warning_parts(&CostBasisWarning::BalanceMismatch { sats: 5 }),
            vec![
                TextPart::private("5 sats"),
                TextPart::plain(" in the stored balance have no matching transaction history."),
            ]
        );
    }
    #[test]
    fn balance_price_tooltip_formats_a_zero_balance() {
        assert_eq!(
            balance_price_tooltip(0, Some(66_000.0), "EUR"),
            Some("0.00 EUR".to_string())
        );
    }
    #[test]
    fn balance_price_tooltip_is_absent_without_a_price() {
        assert_eq!(balance_price_tooltip(100_000_000, None, "USD"), None);
    }
    fn exchange() -> AddressScope {
        AddressScope::Exchange {
            id: 1,
            name: None,
            brand_color: None,
        }
    }
    #[test]
    fn exchange_addresses_are_listed_only_with_a_balance() {
        assert!(!item(exchange(), 0).is_listed());
        assert!(item(exchange(), 1).is_listed());
        assert!(item(exchange(), -1).is_listed());
    }
    #[test]
    fn wallet_and_unassigned_addresses_are_listed_at_any_balance() {
        let wallet = AddressScope::Wallet {
            id: 1,
            name: None,
            brand_color: None,
        };
        assert!(item(wallet, 0).is_listed());
        assert!(item(AddressScope::Unassigned, 0).is_listed());
    }
    fn sync_summary(address: &str, stored: usize, inserted: usize) -> TransactionSyncSummary {
        TransactionSyncSummary {
            address: address.to_string(),
            fetched: stored,
            inserted,
            stored,
            truncated: false,
            rate_limited: false,
        }
    }
    #[test]
    fn bulk_sync_toast_aggregates_totals_and_names_the_first_failure() {
        let summary = TransactionSyncBatchSummary {
            synced: vec![
                sync_summary("bc1qfirstaddress", 10, 2),
                sync_summary("bc1qsecondaddress", 5, 0),
            ],
            failed: vec![TransactionSyncFailure {
                address: "bc1qthirdaddress".to_string(),
                error: "address not found".to_string(),
            }],
        };
        let (kind, message) = bulk_sync_summary_toast(&summary);
        assert_eq!(kind, ToastKind::Error);
        assert!(message.contains("Synced 2 addresses"));
        assert!(message.contains("15 transactions stored (2 new)"));
        assert!(message.contains("1 address failed"));
        assert!(message.contains("address not found"));
    }
    #[test]
    fn bulk_sync_toast_reports_a_fully_failed_batch_as_an_error() {
        let summary = TransactionSyncBatchSummary {
            synced: Vec::new(),
            failed: vec![TransactionSyncFailure {
                address: "bc1qfirstaddress".to_string(),
                error: "mempool request failed".to_string(),
            }],
        };
        let (kind, message) = bulk_sync_summary_toast(&summary);
        assert_eq!(kind, ToastKind::Error);
        assert!(message.contains("Could not sync"));
        assert!(message.contains("mempool request failed"));
    }
    #[test]
    fn bulk_sync_toast_reports_rate_limited_addresses_as_info() {
        let summary = TransactionSyncBatchSummary {
            synced: vec![TransactionSyncSummary {
                rate_limited: true,
                ..sync_summary("bc1qfirstaddress", 4, 1)
            }],
            failed: Vec::new(),
        };
        let (kind, message) = bulk_sync_summary_toast(&summary);
        assert_eq!(kind, ToastKind::Info);
        assert!(message.contains("1 address paused on the mempool rate limit"));
    }
    #[test]
    fn exchange_rows_always_show_the_related_search_action() {
        assert_eq!(
            sync_action_title(false, true, true),
            "Find related transactions"
        );
        assert_eq!(
            sync_action_title(false, false, true),
            "Resume indexing (paused on the mempool rate limit)",
        );
        assert_eq!(sync_action_title(false, false, false), "Sync transactions");
        assert_eq!(sync_action_title(true, true, false), "Syncing...");
    }
    #[test]
    fn related_search_toasts_describe_the_provider_wide_result() {
        let empty = TransactionSyncSummary {
            fetched: 0,
            inserted: 0,
            stored: 0,
            ..sync_summary("bc1qexchange", 0, 0)
        };
        let (kind, message) = sync_summary_toast(&empty, true);
        assert_eq!(kind, ToastKind::Info);
        assert!(message.contains("No related transactions found for this exchange"));
        let up_to_date = TransactionSyncSummary {
            fetched: 3,
            inserted: 0,
            stored: 3,
            ..sync_summary("bc1qexchange", 3, 0)
        };
        let (kind, message) = sync_summary_toast(&up_to_date, true);
        assert_eq!(kind, ToastKind::Success);
        assert!(message.contains("Already up to date: 3 related transactions"));
        let stored = TransactionSyncSummary {
            fetched: 3,
            inserted: 2,
            stored: 5,
            ..sync_summary("bc1qexchange", 3, 2)
        };
        let (kind, message) = sync_summary_toast(&stored, true);
        assert_eq!(kind, ToastKind::Success);
        assert!(message.contains("Stored 5 related transactions for this exchange"));
        assert!(message.contains("2 new"));
    }
}
