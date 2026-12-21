//! Exchanges list screen: provider KPIs, ledger accounts, and CSV import.
use super::on_chain_linking::OnChainLinkingDialog;
use crate::api::exchanges::{
    delete_exchange_accounts_api, list_exchange_accounts_api, reconcile_exchange_accounts_api,
};
use crate::app::Route;
use crate::components::{
    import_data_summary_message, use_fiat_currency, use_interface_settings, use_table_page_size,
    use_table_selection, use_table_state, use_toast, BadgeSize, ConfirmDialog,
    ExchangeAccountDialog, ExchangeCountKpi, ExchangeKpiGrid, Icon, IconName, ImportDataDialog,
    PageHeader, ProviderBadge, SortableHeader, TableMessageRow, TablePagination, TableSelection,
    TableSelectionCell, TableSelectionHeader, Toast, ToastKind,
};
use crate::domain::civil_time;
use crate::domain::exchange::{
    ExchangeAccount, ExchangeAccountBulkTarget, ExchangeAccountList, ExchangeAccountRow,
    ExchangeAccountTableQuery, ExchangeReconcileBatchSummary, ExchangeReconcileFailure,
    ImportDataSummary,
};
use crate::domain::table::{SortDirection, TableId};
use dioxus::prelude::*;
use std::collections::BTreeMap;
#[derive(Debug, Clone, PartialEq, Eq)]
enum ExchangeDeleteTarget {
    Selection(Vec<ExchangeAccountRow>),
    All { count: Option<u64> },
}
impl ExchangeDeleteTarget {
    fn into_bulk_target(self) -> ExchangeAccountBulkTarget {
        match self {
            Self::Selection(accounts) => ExchangeAccountBulkTarget::Selection {
                ids: accounts.iter().map(|account| account.id).collect(),
            },
            Self::All { .. } => ExchangeAccountBulkTarget::All,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingExchangeDelete {
    target: ExchangeDeleteTarget,
    bulk: bool,
}
#[component]
pub fn Exchanges() -> Element {
    let mut toast = use_toast();
    let fiat = use_fiat_currency();
    let navigator = use_navigator();
    let mut table = use_table_state(SortDirection::Desc);
    let page_size = use_table_page_size(TableId::ExchangeAccounts);
    let mut show_import_data = use_signal(|| false);
    let mut show_on_chain_linking = use_signal(|| false);
    let mut edit_target = use_signal(|| Option::<ExchangeAccount>::None);
    let mut delete_target = use_signal(|| Option::<PendingExchangeDelete>::None);
    let selection = use_table_selection::<i64>();
    let selected_accounts = use_signal(BTreeMap::<i64, ExchangeAccountRow>::new);
    let confirm_destructive = use_interface_settings().get().confirm_destructive_actions;
    let mut reconciling = use_signal(|| false);
    let reconciling_ids = use_signal(BTreeMap::<i64, bool>::new);
    let mut list = use_resource(move || {
        let _currency = fiat.code();
        async move {
            list_exchange_accounts_api(ExchangeAccountTableQuery {
                table: table.query(page_size.get().rows()),
            })
            .await
            .map_err(|error| error.to_string())
        }
    });
    use_effect(move || {
        if let Some(Ok(data)) = list() {
            if data.page.items.is_empty() && table.page() > 0 {
                table.page.set(table.page() - 1);
            }
        }
    });
    let state = list();
    let loading = state.is_none();
    let kpis = match &state {
        Some(Ok(data)) => Some(data.kpis.clone()),
        _ => None,
    };
    let exchange_count = match &state {
        None => ExchangeCountKpi::Loading,
        Some(Ok(data)) => ExchangeCountKpi::Count(data.page.total),
        Some(Err(_)) => ExchangeCountKpi::Unavailable,
    };
    let conversion_warnings: Vec<String> = state
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .and_then(|data| data.conversion_warning.clone())
        .into_iter()
        .collect();
    let page_rows = match &state {
        Some(Ok(data)) => data.page.items.clone(),
        _ => Vec::new(),
    };
    let page_ids = page_rows.iter().map(|row| row.id).collect::<Vec<_>>();
    let selected_snapshot = selection.snapshot();
    let selected_count = selection.len();
    let all_selected = selection.all_selected(&page_ids);
    let toggle_rows = page_rows.clone();
    let delete_action_label = if selected_count == 0 {
        "Delete all exchanges".to_string()
    } else {
        format!(
            "Delete {selected_count} {}",
            if selected_count == 1 {
                "exchange"
            } else {
                "exchanges"
            },
        )
    };
    let reconcile_action_label = if selected_count == 0 {
        "Reconcile all exchanges".to_string()
    } else {
        format!(
            "Reconcile {selected_count} {}",
            if selected_count == 1 {
                "exchange"
            } else {
                "exchanges"
            },
        )
    };
    let total = match &state {
        Some(Ok(data)) => Some(data.page.total),
        _ => None,
    };
    let content = rsx! {
        div { class: "md3-table-container",
            table { class: "md3-table md3-exchanges-table",
                thead {
                    tr {
                        TableSelectionHeader {
                            all_selected,
                            indeterminate: selection.some_selected(&page_ids) && !all_selected,
                            select_all_label: "Select all exchanges on this page".to_string(),
                            disabled: page_ids.is_empty(),
                            on_toggle_all: move |checked| {
                                set_accounts_selected(
                                    selection,
                                    selected_accounts,
                                    &toggle_rows,
                                    checked,
                                );
                            },
                            div { class: "md3-table-actions",
                                button {
                                    r#type: "button",
                                    class: "md3-icon-button",
                                    disabled: *reconciling.read() || !reconciling_ids.read().is_empty(),
                                    title: "{reconcile_action_label}",
                                    aria_label: "{reconcile_action_label}",
                                    onclick: move |_| {
                                        let target = if selection.is_empty() {
                                            ExchangeAccountBulkTarget::All
                                        } else {
                                            ExchangeAccountBulkTarget::Selection {
                                                ids: selection.selected_ids(),
                                            }
                                        };
                                        reconciling.set(true);
                                        spawn(async move {
                                            match reconcile_exchange_accounts_api(target).await {
                                                Ok(summary) => {
                                                    let (kind, message) = reconcile_batch_summary_toast(&summary);
                                                    toast.show(kind, message);
                                                    if summary.failed.is_empty() {
                                                        clear_account_selection(
                                                            selection,
                                                            selected_accounts,
                                                        );
                                                    }
                                                }
                                                Err(error) => {
                                                    toast.error(format!("Could not reconcile the exchanges: {error}"));
                                                }
                                            }
                                            reconciling.set(false);
                                            list.restart();
                                        });
                                    },
                                    if *reconciling.read() {
                                        "…"
                                    } else {
                                        Icon { name: IconName::Sync, size: 20 }
                                    }
                                }
                                button {
                                    r#type: "button",
                                    class: "md3-icon-button md3-icon-button-danger",
                                    disabled: *reconciling.read() || !reconciling_ids.read().is_empty(),
                                    title: "{delete_action_label}",
                                    aria_label: "{delete_action_label}",
                                    onclick: move |_| {
                                        let target = if selection.is_empty() {
                                            ExchangeDeleteTarget::All { count: total }
                                        } else {
                                            let selected_ids = selection.selected_ids();
                                            let accounts = selected_rows(
                                                &selected_accounts.read(),
                                                &selected_ids,
                                            );
                                            if accounts.is_empty() {
                                                return;
                                            }
                                            ExchangeDeleteTarget::Selection(accounts)
                                        };
                                        if confirm_destructive {
                                            delete_target.set(Some(PendingExchangeDelete {
                                                target,
                                                bulk: true,
                                            }));
                                        } else {
                                            remove_exchanges(
                                                toast,
                                                list,
                                                selection,
                                                selected_accounts,
                                                target,
                                                true,
                                            );
                                        }
                                    },
                                    Icon { name: IconName::Delete, size: 20 }
                                }
                            }
                        }
                        SortableHeader {
                            label: "Account".to_string(),
                            active_direction: table.direction_for("name"),
                            on_sort: move |_| {
                                table.sort("name", SortDirection::Asc);
                                clear_account_selection(selection, selected_accounts);
                            },
                        }
                        th { "Provider" }
                        SortableHeader {
                            label: "Txs".to_string(),
                            active_direction: table.direction_for("txs"),
                            on_sort: move |_| {
                                table.sort("txs", SortDirection::Desc);
                                clear_account_selection(selection, selected_accounts);
                            },
                        }
                        SortableHeader {
                            label: "On-chain Txs".to_string(),
                            active_direction: table.direction_for("onchain"),
                            on_sort: move |_| {
                                table.sort("onchain", SortDirection::Desc);
                                clear_account_selection(selection, selected_accounts);
                            },
                        }
                        SortableHeader {
                            label: "First Transaction".to_string(),
                            active_direction: table.direction_for("first_tx"),
                            on_sort: move |_| {
                                table.sort("first_tx", SortDirection::Desc);
                                clear_account_selection(selection, selected_accounts);
                            },
                        }
                        SortableHeader {
                            label: "Last Transaction".to_string(),
                            active_direction: table.direction_for("last_tx"),
                            on_sort: move |_| {
                                table.sort("last_tx", SortDirection::Desc);
                                clear_account_selection(selection, selected_accounts);
                            },
                        }
                        SortableHeader {
                            label: "Last Modification".to_string(),
                            active_direction: table.direction_for("last_modified"),
                            on_sort: move |_| {
                                table.sort("last_modified", SortDirection::Desc);
                                clear_account_selection(selection, selected_accounts);
                            },
                        }
                    }
                }
                tbody {
                    match &state {
                        None => rsx! {
                            TableMessageRow { colspan: 8, message: "Loading exchanges...".to_string() }
                        },
                        Some(Err(error)) => rsx! {
                            TableMessageRow {
                                colspan: 8,
                                message: format!("Error loading exchanges: {error}"),
                                retry: Some(EventHandler::new(move |_| list.restart())),
                            }
                        },
                        Some(Ok(data)) if data.page.items.is_empty() => rsx! {
                            TableMessageRow {
                                colspan: 8,
                                message: "No exchange accounts with ledger rows yet. Use Import Data to import a CSV export.".to_string(),
                                retry: Some(EventHandler::new(move |_| list.restart())),
                            }
                        },
                        Some(Ok(data)) => rsx! {
                            for row in &data.page.items {
                                {
                                    let view_row = row.clone();
                                    let edit_row = row.clone();
                                    let delete_row = row.clone();
                                    let select_row = row.clone();
                                    let reconcile_id = row.id;
                                    let row_reconciling = reconciling_ids.read().get(&row.id).copied().unwrap_or(false);
                                    let row_selected = selected_snapshot.contains(&row.id);
                                    let first = row
                                        .first_tx_time
                                        .map(civil_time::format_day_month_datetime)
                                        .unwrap_or_else(|| "-".to_string());
                                    let last = row
                                        .last_tx_time
                                        .map(civil_time::format_day_month_datetime)
                                        .unwrap_or_else(|| "-".to_string());
                                    let modified = civil_time::format_date(row.last_modified_at);
                                    rsx! {
                                        tr {
                                            class: if row_selected { "md3-exchange-row md3-table-row-selected" } else { "md3-exchange-row" },
                                            onclick: move |_| {
                                                navigator.push(Route::ExchangeAccountDetail {
                                                    account_id: view_row.id,
                                                    transaction_id: None,
                                                });
                                            },
                                            TableSelectionCell {
                                                checked: row_selected,
                                                label: format!("Select {}", row.name),
                                                on_change: {
                                                    move |checked| {
                                                        set_accounts_selected(
                                                            selection,
                                                            selected_accounts,
                                                            std::slice::from_ref(&select_row),
                                                            checked,
                                                        );
                                                    }
                                                },
                                            }
                                            td {
                                                div { class: "md3-table-actions",
                                                    button {
                                                        r#type: "button",
                                                        class: "md3-icon-button",
                                                        title: if row_reconciling { "Reconciling..." } else { "Run reconciliation" },
                                                        aria_label: if row_reconciling { "Reconciling exchange" } else { "Run reconciliation for this exchange" },
                                                        disabled: row_reconciling || *reconciling.read(),
                                                        onclick: move |event| {
                                                            event.stop_propagation();
                                                            start_row_reconcile(reconciling_ids, toast, list, reconcile_id);
                                                        },
                                                        if row_reconciling {
                                                            "…"
                                                        } else {
                                                            Icon { name: IconName::Sync, size: 20 }
                                                        }
                                                    }
                                                    button {
                                                        r#type: "button",
                                                        class: "md3-icon-button md3-icon-button-danger",
                                                        title: "Remove exchange",
                                                        aria_label: "Remove exchange",
                                                        onclick: move |event| {
                                                            event.stop_propagation();
                                                            let target = ExchangeDeleteTarget::Selection(vec![
                                                                delete_row.clone(),
                                                            ]);
                                                            if confirm_destructive {
                                                                delete_target.set(Some(PendingExchangeDelete {
                                                                    target,
                                                                    bulk: false,
                                                                }));
                                                            } else {
                                                                remove_exchanges(
                                                                    toast,
                                                                    list,
                                                                    selection,
                                                                    selected_accounts,
                                                                    target,
                                                                    false,
                                                                );
                                                            }
                                                        },
                                                        Icon { name: IconName::Delete, size: 20 }
                                                    }
                                                    button {
                                                        r#type: "button",
                                                        class: "md3-icon-button",
                                                        title: "Edit exchange",
                                                        aria_label: "Edit exchange",
                                                        onclick: move |event| {
                                                            event.stop_propagation();
                                                            edit_target.set(Some(ExchangeAccount {
                                                                id: edit_row.id,
                                                                name: edit_row.name.clone(),
                                                                provider_id: edit_row.provider_id,
                                                                provider_name: edit_row.provider_name.clone(),
                                                                created_at: 0,
                                                                last_imported_at: None,
                                                                last_modified_at: edit_row.last_modified_at,
                                                            }));
                                                        },
                                                        Icon { name: IconName::Edit, size: 20 }
                                                    }
                                                }
                                            }
                                            td {
                                                button {
                                                    r#type: "button",
                                                    class: "md3-exchange-name-link",
                                                    aria_label: "Open {row.name}",
                                                    onclick: move |event| {
                                                        event.stop_propagation();
                                                        navigator.push(Route::ExchangeAccountDetail {
                                                            account_id: view_row.id,
                                                            transaction_id: None,
                                                        });
                                                    },
                                                    strong { "{row.name}" }
                                                }
                                            }
                                            td {
                                                if let Some(provider) = &row.provider_name {
                                                    span { class: "md3-exchange-provider md3-exchange-provider-badge",
                                                        ProviderBadge {
                                                            name: provider.clone(),
                                                            color: row.provider_color.clone(),
                                                            size: BadgeSize::Compact,
                                                        }
                                                        "{provider}"
                                                    }
                                                } else {
                                                    "-"
                                                }
                                            }
                                            td { "{row.tx_count}" }
                                            td {
                                                title: "{row.onchain_matched_count} of {row.onchain_total_count} deposit and withdrawal operations matched",
                                                aria_label: "{row.onchain_matched_count} of {row.onchain_total_count} deposit and withdrawal operations matched",
                                                "{row.onchain_matched_count}/{row.onchain_total_count}"
                                            }
                                            td { "{first}" }
                                            td { "{last}" }
                                            td { "{modified}" }
                                        }
                                    }
                                }
                            }
                        },
                    }
                }
            }
        }
        if let Some(total) = total {
            TablePagination {
                page: table.page(),
                page_size: page_size.get(),
                total,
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
    };
    rsx! {
        section { id: "exchanges", class: "md3-screen",
            PageHeader { title: "Exchanges".to_string(),
                div { class: "md3-page-actions",
                    button {
                        r#type: "button",
                        class: "md3-button-tonal",
                        onclick: move |_| show_on_chain_linking.set(true),
                        "On-chain Linking"
                    }
                    button {
                        r#type: "button",
                        class: "md3-button-filled",
                        onclick: move |_| show_import_data.set(true),
                        "Import Data"
                    }
                }
            }
            ExchangeKpiGrid { kpis, exchange_count, warnings: conversion_warnings, loading }
            {content}
        }
        if show_import_data() {
            ImportDataDialog {
                on_close: move | _ | show_import_data
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        .set(false),
                on_imported: move |summary: ImportDataSummary| {
                    toast.success(import_data_summary_message(&summary));
                    show_import_data.set(false);
                    list.restart();
                },
            }
        }
        if show_on_chain_linking() {
            OnChainLinkingDialog {
                on_close: move |_| show_on_chain_linking.set(false),
                on_saved: move |_| {
                    show_on_chain_linking.set(false);
                    toast.success("On-chain linking settings saved.");
                },
            }
        }
        if let Some(account) = edit_target() {
            ExchangeAccountDialog {
                account,
                on_close: move |_| edit_target.set(None),
                on_saved: move |updated: ExchangeAccount| {
                    toast.success(format!("Exchange \"{}\" updated.", updated.name));
                    edit_target.set(None);
                    list.restart();
                },
            }
        }
        if let Some(pending) = delete_target() {
            {
                let target = pending.target;
                let bulk = pending.bulk;
                let (title, message) = match &target {
                    ExchangeDeleteTarget::Selection(accounts) if accounts.len() == 1 => (
                        "Remove Exchange".to_string(),
                        format!(
                            "Remove \"{}\" and all its {} transactions? This cannot be undone.",
                            accounts[0].name, accounts[0].tx_count,
                        ),
                    ),
                    ExchangeDeleteTarget::Selection(accounts) => {
                        let tx_count: i64 = accounts.iter().map(|account| account.tx_count).sum();
                        (
                            "Remove Exchanges".to_string(),
                            format!(
                                "Remove {} selected exchanges and all their {tx_count} transactions? This cannot be undone.",
                                accounts.len(),
                            ),
                        )
                    }
                    ExchangeDeleteTarget::All { count: Some(1) } => (
                        "Remove Exchange".to_string(),
                        "Remove the exchange and all its transactions? This cannot be undone."
                            .to_string(),
                    ),
                    ExchangeDeleteTarget::All { count: Some(count) } => (
                        "Remove Exchanges".to_string(),
                        format!(
                            "Remove all {count} exchanges and all their transactions? This cannot be undone.",
                        ),
                    ),
                    ExchangeDeleteTarget::All { count: None } => (
                        "Remove Exchanges".to_string(),
                        "Remove all exchanges and all their transactions? This cannot be undone."
                            .to_string(),
                    ),
                };
                rsx! {
                    ConfirmDialog {
                        title,
                        message,
                        confirm_text: "Remove".to_string(),
                        cancel_text: "Cancel".to_string(),
                        on_cancel: move | _ | delete_target
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                .set(None),
                        on_confirm: move |_| {
                            let target = target.clone();
                            delete_target.set(None);
                            remove_exchanges(
                                toast,
                                list,
                                selection,
                                selected_accounts,
                                target,
                                bulk,
                            );
                        },
                    }
                }
            }
        }
    }
}
/// Reconcile one exchange row. The row stays disabled until its own request
/// finishes; other rows and the bulk action remain independent.
fn start_row_reconcile(
    mut reconciling_ids: Signal<BTreeMap<i64, bool>>,
    mut toast: Toast,
    mut list: Resource<Result<ExchangeAccountList, String>>,
    exchange_id: i64,
) {
    if reconciling_ids
        .read()
        .get(&exchange_id)
        .copied()
        .unwrap_or(false)
    {
        return;
    }
    reconciling_ids.write().insert(exchange_id, true);
    spawn(async move {
        match reconcile_exchange_accounts_api(ExchangeAccountBulkTarget::Selection {
            ids: vec![exchange_id],
        })
        .await
        {
            Ok(summary) => {
                let (kind, message) = reconcile_batch_summary_toast(&summary);
                toast.show(kind, message);
            }
            Err(error) => toast.error(format!("Could not reconcile the exchange: {error}")),
        }
        reconciling_ids.write().remove(&exchange_id);
        list.restart();
    });
}
fn selected_rows<T: Clone>(selected: &BTreeMap<i64, T>, ids: &[i64]) -> Vec<T> {
    ids.iter()
        .filter_map(|id| selected.get(id).cloned())
        .collect()
}
fn set_accounts_selected(
    mut selection: TableSelection<i64>,
    mut selected_accounts: Signal<BTreeMap<i64, ExchangeAccountRow>>,
    rows: &[ExchangeAccountRow],
    checked: bool,
) {
    let ids = rows.iter().map(|row| row.id).collect::<Vec<_>>();
    selection.set_many(&ids, checked);
    let mut selected_accounts = selected_accounts.write();
    if checked {
        for row in rows {
            selected_accounts.insert(row.id, row.clone());
        }
    } else {
        for row in rows {
            selected_accounts.remove(&row.id);
        }
    }
}
fn clear_account_selection(
    mut selection: TableSelection<i64>,
    mut selected_accounts: Signal<BTreeMap<i64, ExchangeAccountRow>>,
) {
    selection.clear();
    selected_accounts.write().clear();
}
fn remove_exchanges(
    mut toast: Toast,
    mut list: Resource<Result<ExchangeAccountList, String>>,
    mut selection: TableSelection<i64>,
    mut selected_accounts: Signal<BTreeMap<i64, ExchangeAccountRow>>,
    target: ExchangeDeleteTarget,
    bulk: bool,
) {
    let accounts = match &target {
        ExchangeDeleteTarget::Selection(accounts) => accounts.clone(),
        ExchangeDeleteTarget::All { .. } => Vec::new(),
    };
    let ids = accounts
        .iter()
        .map(|account| account.id)
        .collect::<Vec<_>>();
    if matches!(&target, ExchangeDeleteTarget::Selection(accounts) if accounts.is_empty()) {
        return;
    }
    let names = accounts
        .iter()
        .map(|account| account.name.clone())
        .collect::<Vec<_>>();
    let tx_count: i64 = accounts.iter().map(|account| account.tx_count).sum();
    let all_mode = matches!(&target, ExchangeDeleteTarget::All { .. });
    spawn(async move {
        let result = delete_exchange_accounts_api(target.into_bulk_target()).await;
        let succeeded = result.is_ok();
        match result {
            Ok(0) => toast.error("No exchanges were found to remove."),
            Ok(deleted) if all_mode => {
                let (noun, pronoun) = if deleted == 1 {
                    ("exchange", "its")
                } else {
                    ("exchanges", "their")
                };
                toast.success(format!(
                    "Removed {deleted} {noun} and {pronoun} transactions.",
                ));
            }
            Ok(_) if names.len() == 1 => toast.success(format!(
                "Exchange \"{}\" and its {tx_count} transactions removed.",
                names[0],
            )),
            Ok(deleted) => {
                let (noun, pronoun) = if deleted == 1 {
                    ("exchange", "its")
                } else {
                    ("exchanges", "their")
                };
                toast.success(format!(
                    "Removed {deleted} {noun} and {pronoun} {tx_count} transactions.",
                ));
            }
            Err(error) => toast.error(format!("Could not remove the exchanges: {error}")),
        }
        selection.finish_delete(succeeded, bulk, &ids);
        if succeeded {
            if bulk {
                selected_accounts.write().clear();
            } else {
                let mut map = selected_accounts.write();
                for id in &ids {
                    map.remove(id);
                }
            }
        }
        list.restart();
    });
}
/// Toast for a finished bulk reconciliation: the successful count followed by
/// the first failure when one or more accounts could not be reconciled.
fn reconcile_batch_summary_toast(summary: &ExchangeReconcileBatchSummary) -> (ToastKind, String) {
    let reconciled = summary.reconciled;
    let failed = summary.failed.len();
    if failed == 0 {
        return (
            ToastKind::Success,
            format!("Reconciled {reconciled} {}.", exchange_noun(reconciled)),
        );
    }
    let first = &summary.failed[0];
    let first_name = failure_name(first);
    if reconciled == 0 {
        let message = if failed == 1 {
            format!("Could not reconcile \"{first_name}\": {}.", first.error)
        } else {
            format!(
                "Could not reconcile {failed} selected exchanges. First error for \"{first_name}\": {}.",
                first.error,
            )
        };
        return (ToastKind::Error, message);
    }
    (
        ToastKind::Error,
        format!(
            "Reconciled {reconciled} {}. {failed} {} failed (\"{first_name}\": {}).",
            exchange_noun(reconciled),
            exchange_noun(failed),
            first.error,
        ),
    )
}
fn failure_name(failure: &ExchangeReconcileFailure) -> String {
    failure
        .name
        .clone()
        .unwrap_or_else(|| format!("#{}", failure.exchange_id))
}
fn exchange_noun(count: usize) -> &'static str {
    if count == 1 {
        "exchange"
    } else {
        "exchanges"
    }
}
#[cfg(test)]
mod tests {
    use super::{reconcile_batch_summary_toast, selected_rows};
    use crate::components::ToastKind;
    use crate::domain::exchange::{ExchangeReconcileBatchSummary, ExchangeReconcileFailure};
    use std::collections::BTreeMap;
    #[test]
    fn selected_rows_keep_the_selection_order_across_pages() {
        let rows = BTreeMap::from([(2, "Coinbase"), (74, "Kraken"), (99, "Deselected")]);
        assert_eq!(selected_rows(&rows, &[74, 2]), vec!["Kraken", "Coinbase"]);
    }
    #[test]
    fn reconcile_toast_reports_success_and_partial_failures() {
        assert_eq!(
            reconcile_batch_summary_toast(&ExchangeReconcileBatchSummary {
                reconciled: 2,
                failed: Vec::new(),
            },),
            (ToastKind::Success, "Reconciled 2 exchanges.".to_string()),
        );
        let failure = ExchangeReconcileFailure {
            exchange_id: 7,
            name: Some("Kraken".to_string()),
            error: "on-chain cache unavailable".to_string(),
        };
        assert_eq!(
            reconcile_batch_summary_toast(
                &ExchangeReconcileBatchSummary {
                    reconciled: 1,
                    failed: vec![failure.clone()],
                },
            ),
            (
                ToastKind::Error,
                "Reconciled 1 exchange. 1 exchange failed (\"Kraken\": on-chain cache unavailable)."
                    .to_string(),
            ),
        );
        assert_eq!(
            reconcile_batch_summary_toast(
                &ExchangeReconcileBatchSummary {
                    reconciled: 0,
                    failed: vec![
                        failure,
                        ExchangeReconcileFailure {
                            exchange_id: 8,
                            name: None,
                            error: "database unavailable".to_string(),
                        },
                    ],
                },
            ),
            (
                ToastKind::Error,
                "Could not reconcile 2 selected exchanges. First error for \"Kraken\": on-chain cache unavailable."
                    .to_string(),
            ),
        );
    }
}
