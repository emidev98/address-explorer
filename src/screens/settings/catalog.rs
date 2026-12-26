//! Wallet Providers / Exchange Providers sub-settings: the provider table,
//! filters, KPIs, CRUD dialogs, cascade deletion, and CSV import.
use crate::api::addresses::validate_address_api;
use crate::api::catalogs::{
    catalog_providers_delete_preview_api, delete_catalog_providers_api,
    list_catalog_categories_api, list_catalog_providers_api,
};
use crate::components::{
    catalog_delete_summary_message, import_result_toast, read_clipboard_text,
    use_interface_settings, use_table_page_size, use_table_selection, use_table_state, use_toast,
    BadgeSize, CatalogCategoriesDialog, CatalogDeleteDialog, CatalogImportDialog,
    CatalogProviderDialog, Icon, IconName, ImportAddressDialog, ImportAddressOwner, Kpi,
    PageHeader, ProviderAddressesSubrow, ProviderBadge, SortableHeader, TableMessageRow,
    TablePagination, TableSelection, TableSelectionCell, TableSelectionHeader, Toast,
};
use crate::domain::address::AddressImportResult;
use crate::domain::catalog::{
    CatalogBulkTarget, CatalogCategory, CatalogDeleteOutcome, CatalogDeletePreview, CatalogKind,
    CatalogProvider, CatalogProviderPage,
};
use crate::domain::table::{SortDirection, TableId};
use dioxus::prelude::*;
use std::collections::HashSet;
#[component]
pub fn SettingsWalletProviders() -> Element {
    rsx! {
        CatalogSettingsPage { kind: CatalogKind::Wallet }
    }
}
#[component]
pub fn SettingsExchangeProviders() -> Element {
    rsx! {
        CatalogSettingsPage { kind: CatalogKind::Exchange }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct DeleteRequest {
    title: String,
    target: CatalogBulkTarget,
    preview: CatalogDeletePreview,
    bulk: bool,
}
#[component]
fn CatalogSettingsPage(kind: CatalogKind) -> Element {
    let mut toast = use_toast();
    let mut table = use_table_state(SortDirection::Asc);
    let table_id = match kind {
        CatalogKind::Wallet => TableId::WalletProviders,
        CatalogKind::Exchange => TableId::ExchangeProviders,
    };
    let page_size = use_table_page_size(table_id);
    let mut selection = use_table_selection::<i64>();
    let mut show_provider_dialog = use_signal(|| false);
    let mut edit_target = use_signal(|| Option::<CatalogProvider>::None);
    let mut show_categories = use_signal(|| false);
    let mut show_import = use_signal(|| false);
    let mut import_owner = use_signal(|| Option::<ImportAddressOwner>::None);
    let mut show_address_dialog = use_signal(|| false);
    let mut clipboard_text = use_signal(|| Option::<String>::None);
    let mut delete_request = use_signal(|| Option::<DeleteRequest>::None);
    let expanded_providers = use_signal(HashSet::<i64>::new);
    let deleting = use_signal(|| false);
    let confirm_destructive = use_interface_settings().get().confirm_destructive_actions;
    let mut categories = use_resource(move || async move {
        list_catalog_categories_api(kind.as_str().to_string())
            .await
            .map_err(|error| error.to_string())
    });
    let categories_state = categories();
    let (category_options, categories_error) = match &categories_state {
        Some(Ok(list)) => (list.clone(), None),
        Some(Err(error)) => (Vec::new(), Some(error.clone())),
        None => (Vec::new(), None),
    };
    let mut list = use_resource(move || {
        let query = table.query(page_size.get().rows());
        async move {
            list_catalog_providers_api(kind.as_str().to_string(), query)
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
    let totals = match &state {
        Some(Ok(data)) => Some(data.totals),
        _ => None,
    };
    let kpis = [
        totals.map(|totals| totals.providers.to_string()),
        totals.map(|totals| totals.categories.to_string()),
        totals.map(|totals| totals.classified_addresses.to_string()),
        totals.map(|totals| totals.uncategorized.to_string()),
    ];
    let items = match &state {
        Some(Ok(data)) => data.page.items.clone(),
        _ => Vec::new(),
    };
    let page_ids = items.iter().map(|row| row.id).collect::<Vec<_>>();
    let selected_snapshot = selection.snapshot();
    let selected_count = selection.len();
    let delete_action_label = if selected_count == 0 {
        format!("Delete all {}", kind.plural_label())
    } else {
        format!(
            "Delete {selected_count} {}",
            if selected_count == 1 {
                kind.singular_label()
            } else {
                kind.plural_label()
            },
        )
    };
    let all_selected = selection.all_selected(&page_ids);
    let confirm_delete = move |_| {
        if let Some(request) = delete_request() {
            perform_delete(
                kind,
                request.target,
                request.bulk,
                toast,
                list,
                categories,
                selection,
                delete_request,
                deleting,
            );
        }
    };
    let total = match &state {
        Some(Ok(data)) => Some(data.page.total),
        _ => None,
    };
    let colspan = if kind == CatalogKind::Wallet { 7 } else { 6 };
    let content = rsx! {
        div { class: "md3-table-container",
            table { class: "md3-table md3-catalog-table",
                thead {
                    tr {
                        TableSelectionHeader {
                            all_selected,
                            indeterminate: selection.some_selected(&page_ids) && !all_selected,
                            select_all_label: "Select all providers on this page".to_string(),
                            disabled: page_ids.is_empty(),
                            on_toggle_all: move |checked| {
                                selection.set_many(&page_ids, checked);
                            },
                            button {
                                r#type: "button",
                                class: "md3-icon-button md3-icon-button-danger",
                                title: "{delete_action_label}",
                                aria_label: "{delete_action_label}",
                                onclick: move |_| {
                                    let ids = selection.selected_ids();
                                    let (target, title) = if ids.is_empty() {
                                        (CatalogBulkTarget::All, format!("Delete all {}", kind.plural_label()))
                                    } else {
                                        let count = ids.len();
                                        (
                                            CatalogBulkTarget::Selection {
                                                ids,
                                            },
                                            format!(
                                                "Delete {count} selected {}",
                                                if count == 1 { kind.singular_label() } else { kind.plural_label() },
                                            ),
                                        )
                                    };
                                    start_delete(
                                        kind,
                                        target,
                                        true,
                                        title,
                                        confirm_destructive,
                                        toast,
                                        delete_request,
                                        list,
                                        categories,
                                        selection,
                                        deleting,
                                    );
                                },
                                Icon { name: IconName::Delete, size: 20 }
                            }
                        }
                        SortableHeader {
                            label: "Name".to_string(),
                            active_direction: table.direction_for("name"),
                            on_sort: move |_| {
                                table.sort("name", SortDirection::Asc);
                                selection.clear();
                            },
                        }
                        SortableHeader {
                            label: "Category".to_string(),
                            active_direction: table.direction_for("category"),
                            on_sort: move |_| {
                                table.sort("category", SortDirection::Asc);
                                selection.clear();
                            },
                        }
                        SortableHeader {
                            label: "Custody".to_string(),
                            active_direction: table.direction_for("custody"),
                            on_sort: move |_| {
                                table.sort("custody", SortDirection::Asc);
                                selection.clear();
                            },
                        }
                        if kind == CatalogKind::Wallet {
                            SortableHeader {
                                label: "Platform".to_string(),
                                active_direction: table.direction_for("platform"),
                                on_sort: move |_| {
                                    table.sort("platform", SortDirection::Asc);
                                    selection.clear();
                                },
                            }
                        }
                        SortableHeader {
                            label: "Addresses".to_string(),
                            active_direction: table.direction_for("addresses"),
                            on_sort: move |_| {
                                table.sort("addresses", SortDirection::Desc);
                                selection.clear();
                            },
                        }
                    }
                }
                tbody {
                    match &state {
                        None => rsx! {
                            TableMessageRow { colspan, message: format!("Loading {}...", kind.plural_label()) }
                        },
                        Some(Err(error)) => rsx! {
                            TableMessageRow {
                                colspan,
                                message: format!("Error loading {}: {error}", kind.plural_label()),
                                retry: Some(EventHandler::new(move |_| list.restart())),
                            }
                        },
                        Some(Ok(_)) if items.is_empty() => rsx! {
                            TableMessageRow {
                                colspan,
                                message: format!("No {} yet. Create one or import a CSV.", kind.plural_label()),
                                retry: Some(EventHandler::new(move |_| list.restart())),
                            }
                        },
                        Some(Ok(_)) => rsx! {
                            for row in &items {
                                {
                                    let row_id = row.id;
                                    let row_name = row.name.clone();
                                    let row_slug = row.slug.clone();
                                    let row_category = row.category_name.clone();
                                    let row_custody = row.custody_model;
                                    let row_platform = row.platform;
                                    let row_color = row.brand_color.clone();
                                    let row_count = row.address_count;
                                    let row_checked = selected_snapshot.contains(&row_id);
                                    let title = format!("Delete \"{row_name}\"");
                                    let edit_row = row.clone();
                                    let expanded = expanded_providers.read().contains(&row_id);
                                    let subrow_id = provider_addresses_id(kind, row_id);
                                    let row_toggle_label = toggle_label(&row_name, expanded);
                                    let row_toggle_visible = shows_address_toggle(row_count);
                                    let row_owner = ImportAddressOwner {
                                        kind,
                                        id: row_id,
                                        name: row_name.clone(),
                                    };
                                    rsx! {
                                        tr { class: if row_checked { "md3-table-row-selected" } else { "" },
                                            TableSelectionCell {
                                                checked: row_checked,
                                                label: format!("Select {row_name}"),
                                                on_change: move |checked| selection.set(row_id, checked),
                                            }
                                            td {
                                                div { class: "md3-table-actions",
                                                    if row_toggle_visible {
                                                        button {
                                                            r#type: "button",
                                                            class: "md3-icon-button md3-expand-toggle",
                                                            aria_expanded: expanded.to_string(),
                                                            aria_controls: "{subrow_id}",
                                                            title: "{row_toggle_label}",
                                                            aria_label: "{row_toggle_label}",
                                                            onclick: move |_| {
                                                                toggle_provider_visibility(expanded_providers, row_id)
                                                            },
                                                            Icon { name: IconName::ChevronRight, size: 20 }
                                                        }
                                                    }
                                                    button {
                                                        r#type: "button",
                                                        class: "md3-icon-button",
                                                        title: "Add address to {row_name}",
                                                        aria_label: "Add address to {row_name}",
                                                        onclick: move |_| {
                                                            import_owner.set(Some(row_owner.clone()));
                                                            show_address_dialog.set(true);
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
                                                        Icon { name: IconName::Addresses, size: 20 }
                                                    }
                                                    button {
                                                        r#type: "button",
                                                        class: "md3-icon-button",
                                                        title: "Edit",
                                                        aria_label: "Edit {row_name}",
                                                        onclick: {
                                                            let row = edit_row.clone();
                                                            move |_| {
                                                                edit_target.set(Some(row.clone()));
                                                                show_provider_dialog.set(true);
                                                            }
                                                        },
                                                        Icon { name: IconName::Edit, size: 20 }
                                                    }
                                                    button {
                                                        r#type: "button",
                                                        class: "md3-icon-button md3-icon-button-danger",
                                                        title: "{title}",
                                                        aria_label: "{title}",
                                                        onclick: move |_| {
                                                            let target = CatalogBulkTarget::Selection {
                                                                ids: vec![row_id],
                                                            };
                                                            start_delete(
                                                                kind,
                                                                target,
                                                                false,
                                                                title.clone(),
                                                                confirm_destructive,
                                                                toast,
                                                                delete_request,
                                                                list,
                                                                categories,
                                                                selection,
                                                                deleting,
                                                            );
                                                        },
                                                        Icon { name: IconName::Delete, size: 20 }
                                                    }
                                                }
                                            }
                                            td {
                                                div { class: "md3-catalog-name-cell",
                                                    ProviderBadge {
                                                        name: row_name.clone(),
                                                        color: row_color.clone(),
                                                        size: BadgeSize::Compact,
                                                    }
                                                    div {
                                                        strong { "{row_name}" }
                                                        span { class: "text-body-small text-on-surface-variant", "{row_slug}" }
                                                    }
                                                }
                                            }
                                            td {
                                                if let Some(category) = row_category {
                                                    span { class: "md3-category-chip", "{category}" }
                                                } else {
                                                    span { class: "md3-category-chip md3-category-chip-empty", "Uncategorized" }
                                                }
                                            }
                                            td { "{row_custody.map(|model| model.label()).unwrap_or(\"—\")}" }
                                            if kind == CatalogKind::Wallet {
                                                td { "{row_platform.map(|value| value.label()).unwrap_or(\"—\")}" }
                                            }
                                            td { class: "md3-number-cell", "{row_count}" }
                                        }
                                        if expanded && row_toggle_visible {
                                            tr {
                                                id: "{subrow_id}",
                                                class: "md3-catalog-addresses-row",
                                                td { colspan: "{colspan}",
                                                    ProviderAddressesSubrow {
                                                        kind,
                                                        provider_id: row_id,
                                                        provider_name: row_name.clone(),
                                                        on_changed: move |_| list.restart(),
                                                    }
                                                }
                                            }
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
        PageHeader { title: kind.label().to_string(),
            div { class: "md3-page-actions",
                button {
                    r#type: "button",
                    class: "md3-button-tonal",
                    onclick: move | _ |
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                show_categories.set(true),
                    "Manage categories"
                }
                button {
                    r#type: "button",
                    class: "md3-button-tonal",
                    onclick: move |_| show_import.set(true),
                    "Import CSV"
                }
                button {
                    r#type: "button",
                    class: "md3-button-filled",
                    onclick: move |_| {
                        edit_target.set(None);
                        show_provider_dialog.set(true);
                    },
                    "New {kind.singular_label()}"
                }
            }
        }
        div { class: "md3-kpi-grid",
            Kpi {
                title: kind.label().to_string(),
                value: kpis[0].clone(),
                loading,
            }
            Kpi {
                title: "Categories".to_string(),
                value: kpis[1].clone(),
                loading,
            }
            Kpi {
                title: "Classified addresses".to_string(),
                value: kpis[2].clone(),
                loading,
            }
            Kpi {
                title: "Uncategorized".to_string(),
                value: kpis[3].clone(),
                loading,
            }
        }
        if let Some(error) = categories_error {
            p { class: "text-body-small md3-settings-error", "Could not load categories: {error}" }
        }
        {content}
        if show_provider_dialog() {
            CatalogProviderDialog {
                kind,
                entry: edit_target(),
                categories: category_options.clone(),
                on_close: move |_| {
                    show_provider_dialog.set(false);
                    edit_target.set(None);
                },
                on_saved: move |saved: CatalogProvider| {
                    toast.success(format!("\"{}\" saved.", saved.name));
                    show_provider_dialog.set(false);
                    edit_target.set(None);
                    list.restart();
                    categories.restart();
                },
            }
        }
        if show_categories() {
            CatalogCategoriesDialog {
                kind,
                on_close: move |_| {
                    show_categories.set(false);
                    table.reset_page();
                    selection.clear();
                    categories.restart();
                    list.restart();
                },
                on_changed: move |_| {
                    categories.restart();
                    list.restart();
                },
            }
        }
        if show_import() {
            CatalogImportDialog {
                kind,
                on_close: move |_| show_import.set(false),
                on_imported: move |_| {
                    list.restart();
                    categories.restart();
                },
            }
        }
        if show_address_dialog() {
            ImportAddressDialog {
                clipboard_text,
                locked_owner: import_owner(),
                on_close: move |_| {
                    show_address_dialog.set(false);
                    import_owner.set(None);
                    clipboard_text.set(None);
                },
                on_imported: move |result: AddressImportResult| {
                    let (kind, message) = import_result_toast(&result);
                    toast.show(kind, message);
                    show_address_dialog.set(false);
                    import_owner.set(None);
                    clipboard_text.set(None);
                    list.restart();
                },
            }
        }
        if let Some(request) = delete_request() {
            CatalogDeleteDialog {
                title: request.title,
                kind,
                preview: request.preview,
                busy: deleting(),
                on_cancel: move | _ |
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        delete_request.set(None),
                on_confirm: confirm_delete,
            }
        }
    }
}
fn toggle_label(provider_name: &str, expanded: bool) -> String {
    let action = if expanded { "Hide" } else { "Show" };
    format!("{action} addresses for {provider_name}")
}
fn provider_addresses_id(kind: CatalogKind, provider_id: i64) -> String {
    format!("provider-addresses-{}-{provider_id}", kind.as_str())
}
fn shows_address_toggle(address_count: i64) -> bool {
    address_count > 0
}
fn toggle_provider_visibility(mut expanded: Signal<HashSet<i64>>, provider_id: i64) {
    let mut next = expanded.read().clone();
    if !next.insert(provider_id) {
        next.remove(&provider_id);
    }
    expanded.set(next);
}
#[allow(clippy::too_many_arguments)]
fn start_delete(
    kind: CatalogKind,
    target: CatalogBulkTarget,
    bulk: bool,
    title: String,
    confirm_destructive: bool,
    mut toast: Toast,
    mut delete_request: Signal<Option<DeleteRequest>>,
    list: Resource<Result<CatalogProviderPage, String>>,
    categories: Resource<Result<Vec<CatalogCategory>, String>>,
    selection: TableSelection<i64>,
    deleting: Signal<bool>,
) {
    spawn(async move {
        match catalog_providers_delete_preview_api(kind.as_str().to_string(), target.clone()).await
        {
            Ok(preview) => {
                if preview.has_related_rows() || confirm_destructive {
                    delete_request.set(Some(DeleteRequest {
                        title,
                        target,
                        preview,
                        bulk,
                    }));
                } else {
                    perform_delete(
                        kind,
                        target,
                        bulk,
                        toast,
                        list,
                        categories,
                        selection,
                        delete_request,
                        deleting,
                    );
                }
            }
            Err(error) => toast.error(format!("Could not inspect the deletion: {error}")),
        }
    });
}
#[allow(clippy::too_many_arguments)]
fn perform_delete(
    kind: CatalogKind,
    target: CatalogBulkTarget,
    bulk: bool,
    mut toast: Toast,
    mut list: Resource<Result<CatalogProviderPage, String>>,
    mut categories: Resource<Result<Vec<CatalogCategory>, String>>,
    mut selection: TableSelection<i64>,
    mut delete_request: Signal<Option<DeleteRequest>>,
    mut deleting: Signal<bool>,
) {
    deleting.set(true);
    spawn(async move {
        let target_ids = match &target {
            CatalogBulkTarget::Selection { ids } => ids.clone(),
            CatalogBulkTarget::All => Vec::new(),
        };
        let target_for_retry = target.clone();
        match delete_catalog_providers_api(kind.as_str().to_string(), target, true).await {
            Ok(CatalogDeleteOutcome::Deleted(summary)) => {
                toast.success(catalog_delete_summary_message(kind, &summary));
                delete_request.set(None);
                selection.finish_delete(true, bulk, &target_ids);
                list.restart();
                categories.restart();
            }
            Ok(CatalogDeleteOutcome::ConfirmationRequired(preview)) => {
                delete_request.set(Some(DeleteRequest {
                    title: "Confirm deletion".to_string(),
                    target: target_for_retry,
                    preview: *preview,
                    bulk,
                }));
            }
            Err(error) => toast.error(format!("Could not delete: {error}")),
        }
        deleting.set(false);
    });
}
#[cfg(test)]
mod tests {
    use super::{provider_addresses_id, shows_address_toggle, toggle_label};
    use crate::domain::catalog::CatalogKind;

    #[test]
    fn provider_row_toggle_helpers_cover_labels_ids_and_visibility() {
        assert_eq!(toggle_label("Kraken", false), "Show addresses for Kraken");
        assert_eq!(toggle_label("Kraken", true), "Hide addresses for Kraken");
        assert_eq!(
            provider_addresses_id(CatalogKind::Exchange, 7),
            "provider-addresses-exchange-7"
        );
        assert_eq!(
            provider_addresses_id(CatalogKind::Wallet, 7),
            "provider-addresses-wallet-7"
        );
        assert_ne!(
            provider_addresses_id(CatalogKind::Exchange, 7),
            provider_addresses_id(CatalogKind::Exchange, 8)
        );
        assert_ne!(
            provider_addresses_id(CatalogKind::Exchange, 7),
            provider_addresses_id(CatalogKind::Wallet, 7)
        );
        assert!(!shows_address_toggle(0));
        assert!(!shows_address_toggle(-1));
        assert!(shows_address_toggle(1));
    }
}
