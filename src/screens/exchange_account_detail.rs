//! Exchange detail screen: ledger transaction table, inspector, reconciliation,
//! CSV append, and manual on-chain linking.
use crate::api::exchanges::{
    delete_exchange_transactions_api, get_exchange_account_api, get_exchange_transaction_api,
    list_exchange_transactions_api, reconcile_exchange_account_api,
};
use crate::app::Route;
use crate::components::format::{format_btc, format_fiat};
use crate::components::{
    import_data_summary_message, non_empty_tx_hash, use_fiat_currency, use_interface_settings,
    use_table_page_size, use_table_selection, use_table_state, use_toast, ConfirmDialog,
    ExchangeInspector, ExchangeKpiGrid, ExchangeLinkDialog, Icon, IconName, ImportDataDialog,
    PrivateValue, SortableHeader, TableMessageRow, TablePagination, TableSelection,
    TableSelectionCell, TableSelectionHeader, Toast, TxHashButton,
};
use crate::domain::civil_time;
use crate::domain::exchange::csv::is_bitcoin_currency;
use crate::domain::exchange::{
    ExchangeAccountDetail as ExchangeAccountDetailData, ExchangeTransaction,
    ExchangeTransactionBulkTarget, ExchangeTransactionTableQuery, ImportDataSummary,
};
use crate::domain::table::{SortDirection, TableId};
use dioxus::prelude::*;
use std::collections::BTreeMap;
#[derive(Debug, Clone, PartialEq)]
enum TransactionDeleteTarget {
    Selection(Vec<ExchangeTransaction>),
    All { count: Option<u64> },
}
impl TransactionDeleteTarget {
    fn into_bulk_target(self) -> ExchangeTransactionBulkTarget {
        match self {
            Self::Selection(rows) => ExchangeTransactionBulkTarget::Selection {
                ids: rows.iter().map(|row| row.id).collect(),
            },
            Self::All { .. } => ExchangeTransactionBulkTarget::All,
        }
    }
}
#[derive(Debug, Clone, PartialEq)]
struct PendingTransactionDelete {
    target: TransactionDeleteTarget,
    bulk: bool,
}
#[component]
pub fn ExchangeAccountDetail(
    account_id: i64,
    #[props(default)] transaction_id: Option<String>,
) -> Element {
    let exchange_id = account_id;
    let mut toast = use_toast();
    let fiat = use_fiat_currency();
    let navigator = use_navigator();
    let mut table = use_table_state(SortDirection::Desc);
    let page_size = use_table_page_size(TableId::ExchangeTransactions);
    let mut editor_open = use_signal(|| false);
    let mut editor_transaction = use_signal(|| Option::<ExchangeTransaction>::None);
    let mut loaded_query = use_signal(|| Option::<String>::None);
    let mut show_import_data = use_signal(|| false);
    let mut link_target = use_signal(|| Option::<ExchangeTransaction>::None);
    let mut delete_target = use_signal(|| Option::<PendingTransactionDelete>::None);
    let selection = use_table_selection::<i64>();
    let selected_transactions = use_signal(BTreeMap::<i64, ExchangeTransaction>::new);
    let mut reconciling = use_signal(|| false);
    let confirm_destructive = use_interface_settings().get().confirm_destructive_actions;
    let mut detail = use_resource(move || {
        let _currency = fiat.code();
        async move {
            get_exchange_account_api(exchange_id)
                .await
                .map_err(|error| error.to_string())
        }
    });
    let mut transactions = use_resource(move || {
        let _currency = fiat.code();
        async move {
            list_exchange_transactions_api(ExchangeTransactionTableQuery {
                exchange_id,
                table: table.query(page_size.get().rows()),
            })
            .await
            .map_err(|error| error.to_string())
        }
    });
    use_effect(move || {
        if let Some(Ok(data)) = transactions() {
            if data.items.is_empty() && table.page() > 0 {
                table.page.set(table.page() - 1);
            }
        }
    });
    use_effect(use_reactive((&transaction_id,), move |(query,)| {
        let Some(raw_id) = query else {
            if editor_transaction.peek().is_some() {
                editor_open.set(false);
                editor_transaction.set(None);
                loaded_query.set(None);
            }
            return;
        };
        if loaded_query
            .peek()
            .as_ref()
            .is_some_and(|value| value == &raw_id)
        {
            return;
        }
        let Ok(id) = raw_id.parse::<i64>() else {
            return;
        };
        loaded_query.set(Some(raw_id.clone()));
        spawn(async move {
            match get_exchange_transaction_api(exchange_id, id).await {
                Ok(transaction) => {
                    editor_transaction.set(Some(transaction));
                    editor_open.set(true);
                }
                Err(error) => {
                    toast.error(format!("Could not load the selected transaction: {error}"));
                    navigate_to_detail(navigator, exchange_id, None);
                }
            }
        });
    }));
    let state = detail();
    let account = match &state {
        Some(Ok(detail)) => Some(detail.account.clone()),
        _ => None,
    };
    let kpis = match &state {
        Some(Ok(detail)) => Some(detail.kpis.clone()),
        _ => None,
    };
    let table_currency = kpis
        .as_ref()
        .map(|kpi| kpi.fiat_currency.clone())
        .unwrap_or_else(|| fiat.code());
    let conversion_warnings: Vec<String> = state
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .and_then(|detail| detail.conversion_warning.clone())
        .into_iter()
        .collect();
    let loading = state.is_none();
    let close_editor = use_callback(move |_: ()| {
        editor_open.set(false);
        editor_transaction.set(None);
        loaded_query.set(None);
        navigate_to_detail(navigator, exchange_id, None);
    });
    let transaction_state = transactions();
    let page_rows = match &transaction_state {
        Some(Ok(page_data)) => page_data.items.clone(),
        _ => Vec::new(),
    };
    let page_ids = page_rows.iter().map(|row| row.id).collect::<Vec<_>>();
    let selected_snapshot = selection.snapshot();
    let selected_count = selection.len();
    let all_selected = selection.all_selected(&page_ids);
    let toggle_rows = page_rows.clone();
    let show_exchange_tx_hash = match &transaction_state {
        Some(Ok(page_data)) => {
            page_has_exchange_tx_hash(page_data.items.iter().map(|row| row.tx_hash.as_deref()))
        }
        _ => false,
    };
    let transaction_table_colspan = transaction_table_colspan(show_exchange_tx_hash);
    let total = match &transaction_state {
        Some(Ok(page_data)) => Some(page_data.total),
        _ => None,
    };
    let delete_action_label = if selected_count == 0 {
        "Delete all transactions".to_string()
    } else {
        format!(
            "Delete {selected_count} {}",
            if selected_count == 1 {
                "transaction"
            } else {
                "transactions"
            },
        )
    };
    let table_content = rsx! {
        div { class: "md3-table-container",
            table { class: "md3-table md3-exchange-transactions-table",
                thead {
                    tr {
                        TableSelectionHeader {
                            all_selected,
                            indeterminate: selection.some_selected(&page_ids) && !all_selected,
                            select_all_label: "Select all transactions on this page".to_string(),
                            disabled: page_ids.is_empty(),
                            on_toggle_all: move |checked| {
                                set_transactions_selected(
                                    selection,
                                    selected_transactions,
                                    &toggle_rows,
                                    checked,
                                );
                            },
                            button {
                                r#type: "button",
                                class: "md3-icon-button md3-icon-button-danger",
                                title: "{delete_action_label}",
                                aria_label: "{delete_action_label}",
                                onclick: move |_| {
                                    let target = if selection.is_empty() {
                                        TransactionDeleteTarget::All { count: total }
                                    } else {
                                        let selected_ids = selection.selected_ids();
                                        let rows = selected_rows(
                                            &selected_transactions.read(),
                                            &selected_ids,
                                        );
                                        if rows.is_empty() {
                                            return;
                                        }
                                        TransactionDeleteTarget::Selection(rows)
                                    };
                                    let editor_removed = match &target {
                                        TransactionDeleteTarget::Selection(rows) => editor_transaction()
                                            .as_ref()
                                            .is_some_and(|row| rows.iter().any(|selected| selected.id == row.id)),
                                        TransactionDeleteTarget::All { .. } => editor_transaction().is_some(),
                                    };
                                    if editor_removed {
                                        close_editor.call(());
                                    }
                                    if confirm_destructive {
                                        delete_target.set(Some(PendingTransactionDelete {
                                            target,
                                            bulk: true,
                                        }));
                                    } else {
                                        remove_transactions(
                                            toast,
                                            detail,
                                            transactions,
                                            exchange_id,
                                            selection,
                                            selected_transactions,
                                            target,
                                            true,
                                        );
                                    }
                                },
                                Icon { name: IconName::Delete, size: 20 }
                            }
                        }
                        SortableHeader {
                            label: "Date".to_string(),
                            active_direction: table.direction_for("date"),
                            on_sort: move |_| {
                                table.sort("date", SortDirection::Desc);
                                clear_transaction_selection(selection, selected_transactions);
                            },
                        }
                        SortableHeader {
                            label: "Type".to_string(),
                            active_direction: table.direction_for("type"),
                            on_sort: move |_| {
                                table.sort("type", SortDirection::Asc);
                                clear_transaction_selection(selection, selected_transactions);
                            },
                        }
                        SortableHeader {
                            label: "Amount".to_string(),
                            active_direction: table.direction_for("amount"),
                            on_sort: move |_| {
                                table.sort("amount", SortDirection::Desc);
                                clear_transaction_selection(selection, selected_transactions);
                            },
                        }
                        th { "Value ({table_currency})" }
                        SortableHeader {
                            label: "Fee".to_string(),
                            active_direction: table.direction_for("fee"),
                            on_sort: move |_| {
                                table.sort("fee", SortDirection::Desc);
                                clear_transaction_selection(selection, selected_transactions);
                            },
                        }
                        SortableHeader {
                            label: "On-chain".to_string(),
                            active_direction: table.direction_for("on_chain"),
                            on_sort: move |_| {
                                table.sort("on_chain", SortDirection::Asc);
                                clear_transaction_selection(selection, selected_transactions);
                            },
                        }
                        if show_exchange_tx_hash {
                            SortableHeader {
                                label: "Exchange Tx Hash".to_string(),
                                active_direction: table.direction_for("tx_hash"),
                                on_sort: move |_| {
                                    table.sort("tx_hash", SortDirection::Asc);
                                    clear_transaction_selection(selection, selected_transactions);
                                },
                            }
                        }
                        SortableHeader {
                            label: "Description".to_string(),
                            active_direction: table.direction_for("description"),
                            on_sort: move |_| {
                                table.sort("description", SortDirection::Asc);
                                clear_transaction_selection(selection, selected_transactions);
                            },
                        }
                    }
                }
                tbody {
                    match &transaction_state {
                        None => rsx! {
                            TableMessageRow { colspan: transaction_table_colspan, message: "Loading transactions...".to_string() }
                        },
                        Some(Err(error)) => rsx! {
                            TableMessageRow {
                                colspan: transaction_table_colspan,
                                message: format!("Error loading transactions: {error}"),
                                retry: Some(EventHandler::new(move |_| transactions.restart())),
                            }
                        },
                        Some(Ok(page_data)) if page_data.items.is_empty() => rsx! {
                            TableMessageRow {
                                colspan: transaction_table_colspan,
                                message: "No transactions imported yet. Import a CSV or add a transaction manually.".to_string(),
                                retry: Some(EventHandler::new(move |_| transactions.restart())),
                            }
                        },
                        Some(Ok(page_data)) => rsx! {
                            for transaction in &page_data.items {
                                {
                                    let row = transaction.clone();
                                    let edit_row = row.clone();
                                    let edit_action_row = row.clone();
                                    let delete_row = row.clone();
                                    let link_row = row.clone();
                                    let select_row = row.clone();
                                    let inspector_selected = editor_transaction().as_ref().map(|row| row.id)
                                        == Some(row.id);
                                    let row_selected = selected_snapshot.contains(&row.id);
                                    let linkable = matches!(
                                        row.tx_type,
                                        crate::domain::exchange::ExchangeTxType::Deposit
                                        | crate::domain::exchange::ExchangeTxType::Withdrawal
                                    );
                                    let linked = row.on_chain_link.is_some() || row.matched_tx_id.is_some();
                                    let on_chain = row
                                        .on_chain_link
                                        .as_ref()
                                        .map(|link| link.txid.clone())
                                        .or_else(|| row.matched_tx_id.clone());
                                    let fee = format_fee(
                                        row.fee,
                                        row.fee_currency.as_deref(),
                                        row.converted_fee_amount.zip(row.converted_fee_currency.as_deref()),
                                    );
                                    let fee_sensitive = row.fee.is_some();
                                    rsx! {
                                        tr {
                                            class: if inspector_selected && row_selected { "md3-exchange-selected-row md3-table-row-selected" } else if inspector_selected { "md3-exchange-selected-row" } else if row_selected { "md3-table-row-selected" } else { "" },
                                            onclick: move |_| {
                                                editor_transaction.set(Some(edit_row.clone()));
                                                editor_open.set(true);
                                                loaded_query.set(Some(edit_row.id.to_string()));
                                                navigate_to_detail(navigator, exchange_id, Some(edit_row.id));
                                            },
                                            TableSelectionCell {
                                                checked: row_selected,
                                                label: format!("Select {} transaction", row.tx_type.as_str()),
                                                on_change: {
                                                    move |checked| {
                                                        set_transactions_selected(
                                                            selection,
                                                            selected_transactions,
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
                                                        class: "md3-icon-button md3-icon-button-danger",
                                                        title: "Remove transaction",
                                                        aria_label: "Remove transaction",
                                                        onclick: move |event| {
                                                            event.stop_propagation();
                                                            if editor_transaction().as_ref().is_some_and(|row| row.id == delete_row.id) {
                                                                close_editor.call(());
                                                            }
                                                            let target = TransactionDeleteTarget::Selection(vec![
                                                                delete_row.clone(),
                                                            ]);
                                                            if confirm_destructive {
                                                                delete_target.set(Some(PendingTransactionDelete {
                                                                    target,
                                                                    bulk: false,
                                                                }));
                                                            } else {
                                                                remove_transactions(
                                                                    toast,
                                                                    detail,
                                                                    transactions,
                                                                    exchange_id,
                                                                    selection,
                                                                    selected_transactions,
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
                                                        title: "Edit transaction",
                                                        aria_label: "Edit transaction",
                                                        onclick: move |event| {
                                                            event.stop_propagation();
                                                            editor_transaction.set(Some(edit_action_row.clone()));
                                                            editor_open.set(true);
                                                            loaded_query.set(Some(edit_action_row.id.to_string()));
                                                            navigate_to_detail(navigator, exchange_id, Some(edit_action_row.id));
                                                        },
                                                        Icon { name: IconName::Edit, size: 20 }
                                                    }
                                                }
                                            }
                                            td { "{civil_time::format_datetime(row.timestamp)}" }
                                            td {
                                                button {
                                                    r#type: "button",
                                                    class: "md3-exchange-type-cell",
                                                    disabled: !linkable,
                                                    title: if linkable { if linked { "View on-chain link" } else { "Link on-chain transaction" } } else { "Only deposits and withdrawals can be linked" },
                                                    onclick: move |event| {
                                                        event.stop_propagation();
                                                        if linkable {
                                                            link_target.set(Some(link_row.clone()));
                                                        }
                                                    },
                                                    span { class: if linked { "md3-exchange-chip md3-exchange-chip-success" } else { "md3-exchange-chip" },
                                                        "{row.tx_type.as_str()}"
                                                    }
                                                    if linkable {
                                                        span { class: "md3-exchange-link-icon", "↗" }
                                                    }
                                                }
                                            }
                                            td {
                                                span { class: if row.amount_sats < 0 { "md3-exchange-amount-negative" } else { "md3-exchange-amount-positive" },
                                                    PrivateValue { text: format_btc(row.amount_sats) }
                                                }
                                            }
                                            td {
                                                if let Some(amount) = row.converted_fiat_amount {
                                                    PrivateValue {
                                                        text: format_fiat(amount, row.converted_fiat_currency.as_deref().unwrap_or(table_currency.as_str())),
                                                    }
                                                } else {
                                                    "-"
                                                }
                                            }
                                            td {
                                                if fee_sensitive {
                                                    PrivateValue { text: fee }
                                                } else {
                                                    "{fee}"
                                                }
                                            }
                                            td { TxHashButton { hash: on_chain } }
                                            if show_exchange_tx_hash {
                                                td { TxHashButton { hash: row.tx_hash.clone() } }
                                            }
                                            td { "{row.description.as_deref().unwrap_or(\"-\")}" }
                                        }
                                    }
                                }
                            }
                        }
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
    if loading {
        return rsx! {
            section { class: "md3-screen",
                p { class: "text-body-medium text-on-surface-variant", "Loading exchange..." }
            }
        };
    }
    let Some(account) = account else {
        return rsx! {
            section { class: "md3-screen",
                Link { to: Route::Exchanges {}, class: "md3-button-text", "← Back to exchanges" }
                section { class: "md3-card md3-card-elevated",
                    h2 { class: "text-headline-medium leading-headline-medium text-on-surface",
                        "Exchange not found"
                    }
                    p { class: "text-body-medium text-on-surface-variant",
                        "The selected exchange account is not available locally."
                    }
                }
            }
        };
    };
    let inspector_key = editor_transaction()
        .as_ref()
        .map(|row| row.id.to_string())
        .unwrap_or_else(|| "new".to_string());
    rsx! {
        section { id: "exchange-detail", class: "md3-screen md3-exchange-detail",
            div { class: "md3-page-header",
                div { class: "md3-exchange-title-row",
                    Link {
                        to: Route::Exchanges {},
                        class: "md3-icon-button md3-exchange-back-button",
                        aria_label: "Back to exchanges",
                        title: "Back to exchanges",
                        Icon { name: IconName::Back, size: 20 }
                    }
                    h2 { class: "text-headline-medium leading-headline-medium text-on-surface",
                        "{account.name}"
                    }
                    if let Some(provider) = &account.provider_name {
                        span { class: "md3-exchange-provider", "{provider}" }
                    }
                }
                div { class: "md3-exchange-toolbar",
                    button {
                        r#type: "button",
                        class: "md3-button-tonal",
                        onclick: move |_| {
                            editor_transaction.set(None);
                            editor_open.set(true);
                            loaded_query.set(None);
                            navigate_to_detail(navigator, exchange_id, None);
                        },
                        "+ Add transaction"
                    }
                    button {
                        r#type: "button",
                        class: "md3-button-tonal",
                        onclick: move | _ |
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                show_import_data.set(true),
                        "Import Data"
                    }
                    button {
                        r#type: "button",
                        class: "md3-button-filled",
                        disabled: *reconciling.read(),
                        onclick: move |_| {
                            reconciling.set(true);
                            spawn(async move {
                                match reconcile_exchange_account_api(exchange_id).await {
                                    Ok(()) => toast.success("Exchange reconciliation complete."),
                                    Err(error) => {
                                        toast.error(format!("Could not reconcile this exchange: {error}"))
                                    }
                                }
                                reconciling.set(false);
                                detail.restart();
                                transactions.restart();
                            });
                        },
                        if *reconciling.read() {
                            "Reconciling..."
                        } else {
                            "Run reconciliation"
                        }
                    }
                }
            }
            ExchangeKpiGrid { kpis, warnings: conversion_warnings, loading: false }
            div { class: if editor_open() { "md3-exchange-workbench md3-exchange-workbench-inspector" } else { "md3-exchange-workbench" },
                div { class: "md3-exchange-table-pane", {table_content} }
                if editor_open() {
                    ExchangeInspector {
                        key: "{inspector_key}",
                        exchange_id,
                        transaction: editor_transaction(),
                        on_close: move | _ |
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                close_editor.call(()),
                        on_saved: move |saved: ExchangeTransaction| {
                            toast.success("Exchange transaction saved.");
                            close_editor.call(());
                            detail.restart();
                            transactions.restart();
                            let _ = saved;
                        },
                    }
                }
            }
        }
        if show_import_data() {
            ImportDataDialog {
                exchange_id: Some(exchange_id),
                exchange_name: Some(account
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        .name.clone()),
                on_close: move |_| show_import_data.set(false),
                on_imported: move |summary: ImportDataSummary| {
                    toast.success(import_data_summary_message(&summary));
                    show_import_data.set(false);
                    detail.restart();
                    transactions.restart();
                },
            }
        }
        if let Some(transaction) = link_target() {
            {
                let linked_id = transaction.id;
                rsx! {
                    ExchangeLinkDialog {
                        key: "{transaction.id}",
                        transaction,
                        on_close: move |_| link_target.set(None),
                        on_changed: move |_| {
                            if editor_transaction().as_ref().is_some_and(|row| row.id == linked_id) {
                                close_editor.call(());
                            }
                            link_target.set(None);
                            toast.success("On-chain link updated.");
                            detail.restart();
                            transactions.restart();
                        },
                    }
                }
            }
        }
        if let Some(pending) = delete_target() {
            {
                let target = pending.target;
                let bulk = pending.bulk;
                let (title, message) = match &target {
                    TransactionDeleteTarget::Selection(rows) if rows.len() == 1 => (
                        "Remove transaction".to_string(),
                        format!(
                            "Remove this {} transaction from {}?",
                            rows[0].tx_type.as_str(),
                            account.name,
                        ),
                    ),
                    TransactionDeleteTarget::Selection(rows) => (
                        "Remove transactions".to_string(),
                        format!(
                            "Remove {} selected transactions from {}? This cannot be undone.",
                            rows.len(),
                            account.name,
                        ),
                    ),
                    TransactionDeleteTarget::All { count: Some(1) } => (
                        "Remove transaction".to_string(),
                        format!("Remove the transaction from {}?", account.name),
                    ),
                    TransactionDeleteTarget::All { count: Some(count) } => (
                        "Remove transactions".to_string(),
                        format!(
                            "Remove all {count} transactions from {}? This cannot be undone.",
                            account.name,
                        ),
                    ),
                    TransactionDeleteTarget::All { count: None } => (
                        "Remove transactions".to_string(),
                        format!(
                            "Remove all transactions from {}? This cannot be undone.",
                            account.name,
                        ),
                    ),
                };
                rsx! {
                    ConfirmDialog {
                        title,
                        message,
                        confirm_text: "Remove".to_string(),
                        cancel_text: "Cancel".to_string(),
                        on_cancel: move | _ |
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                delete_target.set(None),
                        on_confirm: move |_| {
                            let target = target.clone();
                            let editor_removed = match &target {
                                TransactionDeleteTarget::Selection(rows) => editor_transaction()
                                    .as_ref()
                                    .is_some_and(|row| rows.iter().any(|selected| selected.id == row.id)),
                                TransactionDeleteTarget::All { .. } => editor_transaction().is_some(),
                            };
                            if editor_removed {
                                close_editor.call(());
                            }
                            delete_target.set(None);
                            remove_transactions(
                                toast,
                                detail,
                                transactions,
                                exchange_id,
                                selection,
                                selected_transactions,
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
fn selected_rows<T: Clone>(selected: &BTreeMap<i64, T>, ids: &[i64]) -> Vec<T> {
    ids.iter()
        .filter_map(|id| selected.get(id).cloned())
        .collect()
}
fn set_transactions_selected(
    mut selection: TableSelection<i64>,
    mut selected_transactions: Signal<BTreeMap<i64, ExchangeTransaction>>,
    rows: &[ExchangeTransaction],
    checked: bool,
) {
    let ids = rows.iter().map(|row| row.id).collect::<Vec<_>>();
    selection.set_many(&ids, checked);
    let mut selected_transactions = selected_transactions.write();
    if checked {
        for row in rows {
            selected_transactions.insert(row.id, row.clone());
        }
    } else {
        for row in rows {
            selected_transactions.remove(&row.id);
        }
    }
}
fn clear_transaction_selection(
    mut selection: TableSelection<i64>,
    mut selected_transactions: Signal<BTreeMap<i64, ExchangeTransaction>>,
) {
    selection.clear();
    selected_transactions.write().clear();
}
fn navigate_to_detail(
    navigator: dioxus::router::Navigator,
    exchange_id: i64,
    transaction_id: Option<i64>,
) {
    navigator.replace(Route::ExchangeAccountDetail {
        account_id: exchange_id,
        transaction_id: transaction_id.map(|id| id.to_string()),
    });
}
#[allow(clippy::too_many_arguments)]
fn remove_transactions(
    mut toast: Toast,
    mut detail: Resource<Result<ExchangeAccountDetailData, String>>,
    mut transactions: Resource<
        Result<crate::domain::table::TablePage<ExchangeTransaction>, String>,
    >,
    exchange_id: i64,
    mut selection: TableSelection<i64>,
    mut selected_transactions: Signal<BTreeMap<i64, ExchangeTransaction>>,
    target: TransactionDeleteTarget,
    bulk: bool,
) {
    let target_ids = match &target {
        TransactionDeleteTarget::Selection(rows) => {
            rows.iter().map(|row| row.id).collect::<Vec<_>>()
        }
        TransactionDeleteTarget::All { .. } => Vec::new(),
    };
    if matches!(&target, TransactionDeleteTarget::Selection(rows) if rows.is_empty()) {
        return;
    }
    spawn(async move {
        let result = delete_exchange_transactions_api(exchange_id, target.into_bulk_target()).await;
        let succeeded = result.is_ok();
        match result {
            Ok(0) => toast.error("No exchange transactions were found to remove."),
            Ok(1) => toast.success("Exchange transaction removed."),
            Ok(deleted) => toast.success(format!("Removed {deleted} exchange transactions.")),
            Err(error) => toast.error(format!("Could not remove the transactions: {error}")),
        }
        selection.finish_delete(succeeded, bulk, &target_ids);
        if succeeded {
            if bulk {
                selected_transactions.write().clear();
            } else {
                let mut map = selected_transactions.write();
                for id in &target_ids {
                    map.remove(id);
                }
            }
        }
        detail.restart();
        transactions.restart();
    });
}
fn page_has_exchange_tx_hash<'a>(hashes: impl IntoIterator<Item = Option<&'a str>>) -> bool {
    hashes
        .into_iter()
        .any(|hash| non_empty_tx_hash(hash).is_some())
}
fn transaction_table_colspan(show_exchange_tx_hash: bool) -> usize {
    if show_exchange_tx_hash {
        10
    } else {
        9
    }
}
fn format_fee(fee: Option<f64>, currency: Option<&str>, converted: Option<(f64, &str)>) -> String {
    let Some(fee) = fee else {
        return "-".to_string();
    };
    let Some(currency) = currency else {
        return format!("{fee}");
    };
    if is_bitcoin_currency(currency) {
        return format_btc(fee.round() as i64);
    }
    match converted {
        Some((amount, target)) => format_fiat(amount, target),
        None => "-".to_string(),
    }
}
#[cfg(test)]
mod tests {
    use super::{format_fee, page_has_exchange_tx_hash, transaction_table_colspan};

    #[test]
    fn page_visibility_requires_at_least_one_non_empty_exchange_hash() {
        assert!(!page_has_exchange_tx_hash(
            std::iter::empty::<Option<&str>>()
        ));
        assert!(!page_has_exchange_tx_hash([None, Some(""), Some(" \t")]));
        assert!(page_has_exchange_tx_hash([
            None,
            Some(" \t"),
            Some("0123456789abcdef"),
        ]));
    }

    #[test]
    fn transaction_table_colspan_tracks_the_optional_hash_column() {
        assert_eq!(transaction_table_colspan(true), 10);
        assert_eq!(transaction_table_colspan(false), 9);
    }

    #[test]
    fn fiat_fees_prefer_the_converted_value_and_btc_fees_stay_btc() {
        assert_eq!(
            format_fee(Some(10.0), Some("EUR"), Some((12.0, "USD"))),
            "$12.00"
        );
        assert_eq!(format_fee(Some(10.0), Some("EUR"), None), "-");
        assert_eq!(
            format_fee(Some(10_000.0), Some("BTC"), Some((1.0, "USD"))),
            "0.0001 ₿",
        );
        assert_eq!(format_fee(None, Some("EUR"), None), "-");
    }
}
