use crate::components::format::format_address;
use crate::components::{use_toast, CatalogSelect, Modal, Toast, ToastKind};
use crate::domain::address::{
    AddressImportResult, AddressIndexingMode, AddressSaveOutcome, AddressScope, StoredAddress,
};
use crate::domain::catalog::CatalogKind;
use dioxus::prelude::*;
/// Owner kind chosen in the import dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnerKind {
    Exchange,
    Wallet,
}
/// Mode of the dialog: import a new address or modify a stored one.
///
/// Import is create-only: an already stored address is rejected as a
/// duplicate and the dialog stays open. Modify updates the description and
/// owner classification of the address it is prefilled with; the address
/// itself is the identity of the row and cannot be edited.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ImportAddressDialogMode {
    /// Import a new address (the default).
    #[default]
    Import,
    /// Modify the stored address the dialog is prefilled with.
    Modify(AddressEditData),
}
/// Stored-address data prefilling the dialog in modify mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressEditData {
    pub address: String,
    pub description: Option<String>,
    /// Owner classification, carried with the catalog ids the selects
    /// preselect.
    pub scope: AddressScope,
}
/// Provider locked to the row action that opened the dialog.
///
/// In import mode it presets the owner; in modify mode it locks the owner
/// controls while keeping the prefilled owner ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportAddressOwner {
    pub kind: CatalogKind,
    pub id: i64,
    pub name: String,
}
/// Description and owner reference gathered by the dialog for one import.
///
/// At most one of `exchange_id`/`wallet_id` is provided: the dialog renders a
/// catalog select only for the chosen owner kind, so the two selections stay
/// mutually exclusive in the UI, and the server rejects conflicting pairs as
/// a final boundary.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct ImportDraft {
    description: String,
    exchange_id: Option<i64>,
    wallet_id: Option<i64>,
}
/// Modal dialog that imports a Bitcoin address or modifies a stored one.
///
/// The dialog is mounted only while it is open, in the given `mode`.
///
/// In **import** mode `clipboard_text` (set only after the page validates it
/// with rust-bitcoin) pastes into the input; nothing is imported until the
/// user reviews the options and confirms. Both confirm actions store the
/// address through `save_address_api`, which validates the input on the
/// server: **Import and index** also indexes the transaction history, while
/// **Import** stores the address and its statistics without indexing so it can
/// be synced later. An address that is already stored is reported as a
/// duplicate: nothing is saved and the dialog stays open.
///
/// In **modify** mode the form is prefilled from the stored row, the
/// address input is read-only (it is the identity of the row), and
/// confirming updates the description and, when the owner is not locked, the
/// owner classification through `update_address_api` without touching
/// statistics. Changing the owner to an exchange clears the address's
/// previously indexed on-chain transactions so only related ones are rebuilt
/// afterwards.
#[component]
pub fn ImportAddressDialog(
    clipboard_text: Signal<Option<String>>,
    on_close: EventHandler<()>,
    on_imported: EventHandler<AddressImportResult>,
    #[props(default)] on_updated: EventHandler<StoredAddress>,
    #[props(default)] mode: ImportAddressDialogMode,
    #[props(default)] locked_owner: Option<ImportAddressOwner>,
) -> Element {
    let edit = match &mode {
        ImportAddressDialogMode::Modify(edit) => Some(edit.clone()),
        ImportAddressDialogMode::Import => None,
    };
    let (edit_owner, edit_exchange_id, edit_wallet_id) = match &edit {
        Some(edit) => match &edit.scope {
            AddressScope::Exchange { id, .. } => (Some(OwnerKind::Exchange), Some(*id), None),
            AddressScope::Wallet { id, .. } => (Some(OwnerKind::Wallet), None, Some(*id)),
            AddressScope::Unassigned => (None, None, None),
        },
        None => (None, None, None),
    };
    let toast = use_toast();
    let modifying = edit.is_some();
    let locked = locked_owner.as_ref();
    let locking = owner_locking(modifying, locked);
    let (preset_owner, preset_exchange_id, preset_wallet_id) = match locked {
        Some(preset) => preset_owner(preset),
        None => (None, None, None),
    };
    let mut address = use_signal(|| edit.clone().map(|edit| edit.address).unwrap_or_default());
    let loading = use_signal(|| Option::<AddressIndexingMode>::None);
    let mut handled_clipboard = use_signal(|| Option::<String>::None);
    let mut description = use_signal(|| edit.and_then(|edit| edit.description).unwrap_or_default());
    let mut selected_owner = use_signal(|| if modifying { edit_owner } else { preset_owner });
    let mut exchange_id = use_signal(|| {
        if modifying {
            edit_exchange_id
        } else {
            preset_exchange_id
        }
    });
    let mut wallet_id = use_signal(|| {
        if modifying {
            edit_wallet_id
        } else {
            preset_wallet_id
        }
    });
    use_effect(move || {
        if modifying {
            return;
        }
        let Some(text) = clipboard_text() else {
            return;
        };
        let clipboard_address = text.trim().to_string();
        if clipboard_address.is_empty() || handled_clipboard() == Some(clipboard_address.clone()) {
            return;
        }
        handled_clipboard.set(Some(clipboard_address.clone()));
        address.set(clipboard_address);
    });
    let mut submit = move |indexing: Option<AddressIndexingMode>| {
        let mut toast = toast;
        let current = address().trim().to_string();
        if current.is_empty() {
            toast.error("Enter a Bitcoin address.");
            return;
        }
        address.set(current.clone());
        let draft = ImportDraft {
            description: description().trim().to_string(),
            exchange_id: exchange_id(),
            wallet_id: wallet_id(),
        };
        match selected_owner() {
            Some(OwnerKind::Exchange) if draft.exchange_id.is_none() => {
                toast.error("Choose an exchange provider to tag the address with.");
                return;
            }
            Some(OwnerKind::Wallet) if draft.wallet_id.is_none() => {
                toast.error("Choose a wallet provider to tag the address with.");
                return;
            }
            _ => {}
        }
        if modifying {
            update_address(draft, loading, toast, on_updated, current);
        } else if let Some(indexing) = indexing {
            import_address(
                address,
                draft,
                loading,
                toast,
                on_imported,
                current,
                indexing,
            );
        }
    };
    let title = dialog_title(modifying, locked);
    let guidance = dialog_guidance(modifying, locking);
    let loading_value = *loading.read();
    let busy = loading_value.is_some();
    rsx! {
        Modal {
            title,
            title_id: "import-address-title".to_string(),
            on_close: move | _
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        | on_close.call(()),
            p { class: "text-body-medium text-on-surface-variant", "{guidance}" }
            label {
                class: "text-body-medium text-on-surface-variant",
                r#for: "import-address-input",
                "Bitcoin address"
            }
            div { class: "md3-text-field",
                input {
                    id: "import-address-input",
                    class: "md3-input",
                    value: "{address}",
                    placeholder: "Bitcoin address",
                    autofocus: true,
                    oninput: move | event |
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        address.set(event.value()),
                    disabled: modifying || busy,
                }
            }
            label {
                class: "text-body-medium text-on-surface-variant",
                r#for: "import-address-description",
                "Description (optional)"
            }
            div { class: "md3-text-field",
                input {
                    id: "import-address-description",
                    class: "md3-input",
                    value: "{description}",
                    placeholder: "e.g. Savings, cold storage",
                    oninput: move |event| description.set(event.value()),
                    disabled: busy,
                }
            }
            if let Some(preset) = locked {
                label {
                    class: "text-body-medium text-on-surface-variant",
                    r#for: "import-address-locked-owner",
                    "{owner_field_label(preset.kind)}"
                }
                CatalogSelect {
                    kind: preset.kind,
                    value: Some(preset.id),
                    on_change: move |_| {},
                    disabled: true,
                    id: "import-address-locked-owner".to_string(),
                    placeholder: format!("Select {}", owner_field_label(preset.kind).to_lowercase()),
                }
            }
            label {
                hidden: locking,
                class: "text-body-medium text-on-surface-variant",
                "Owner (optional)"
            }
            div {
                hidden: locking,
                class: "md3-chip-group",
                role: "group",
                aria_label: "Owner",
                button {
                    r#type: "button",
                    class: if selected_owner().is_none() { "md3-chip md3-chip-selected" } else { "md3-chip" },
                    aria_pressed: selected_owner().is_none().to_string(),
                    disabled: busy,
                    onclick: move |_| {
                        selected_owner.set(None);
                        exchange_id.set(None);
                        wallet_id.set(None);
                    },
                    "No owner"
                }
                button {
                    r#type: "button",
                    class: if selected_owner() == Some(OwnerKind::Wallet) { "md3-chip md3-chip-selected" } else { "md3-chip" },
                    aria_pressed: (selected_owner() == Some(OwnerKind::Wallet))
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    .to_string(),
                    disabled: busy,
                    onclick: move |_| {
                        selected_owner.set(Some(OwnerKind::Wallet));
                        exchange_id.set(None);
                    },
                    "Wallet"
                }
                button {
                    r#type: "button",
                    class: if selected_owner() == Some(OwnerKind::Exchange) { "md3-chip md3-chip-selected" } else { "md3-chip" },
                    aria_pressed: (selected_owner() == Some(OwnerKind::Exchange)).to_string(),
                    disabled: busy,
                    onclick: move |_| {
                        selected_owner.set(Some(OwnerKind::Exchange));
                        wallet_id.set(None);
                    },
                    "Exchange"
                }
            }
            div { hidden: locking,
                if let Some(OwnerKind::Wallet) = selected_owner() {
                    CatalogSelect {
                        kind: CatalogKind::Wallet,
                        value: wallet_id(),
                        on_change: move |selected| wallet_id.set(selected),
                        disabled: busy,
                        id: "import-address-wallet".to_string(),
                        placeholder: "Select a wallet provider".to_string(),
                    }
                }
                if let Some(OwnerKind::Exchange) = selected_owner() {
                    CatalogSelect {
                        kind: CatalogKind::Exchange,
                        value: exchange_id(),
                        on_change: move |selected| exchange_id.set(selected),
                        disabled: busy,
                        id: "import-address-exchange".to_string(),
                        placeholder: "Select an exchange".to_string(),
                    }
                }
            }
            if modifying && selected_owner() == Some(OwnerKind::Exchange)
                && exchange_id() != edit_exchange_id
            {
                p { class: "text-body-small md3-settings-error",
                    "Saving will clear this address's previously indexed transactions. Save, then use Find related transactions to rebuild only the transactions related to the other stored addresses."
                }
            }
            div { class: "md3-dialog-actions",
                button {
                    r#type: "button",
                    class: "md3-button-text",
                    onclick: move |_| on_close.call(()),
                    disabled: busy,
                    "Cancel"
                }
                if modifying {
                    button {
                        r#type: "button",
                        class: "md3-button-filled",
                        onclick: move |_| submit(None),
                        disabled: busy,
                        "{save_button_label(loading_value)}"
                    }
                } else {
                    button {
                        r#type: "button",
                        class: "md3-button-outlined",
                        onclick: move |_| submit(Some(AddressIndexingMode::Skip)),
                        disabled: busy,
                        "{skip_button_label(loading_value)}"
                    }
                    button {
                        r#type: "button",
                        class: "md3-button-filled",
                        onclick: move |_| submit(Some(AddressIndexingMode::Index)),
                        disabled: busy,
                        "{index_button_label(loading_value)}"
                    }
                }
            }
        }
    }
}
fn owner_locking(_modifying: bool, locked_owner: Option<&ImportAddressOwner>) -> bool {
    locked_owner.is_some()
}
fn dialog_guidance(modifying: bool, locking: bool) -> &'static str {
    if modifying && locking {
        "Update the description (label) of this address. The owner and statistics are untouched."
    } else if modifying {
        "Update the description or the owner of this address. Statistics are untouched. Changing the owner to an exchange clears the previously indexed on-chain transactions; use Find related transactions afterwards to rebuild only the related set."
    } else {
        "Enter a Bitcoin address or paste one from your clipboard. Import and index imports the address and indexes its transactions, which can take a moment for long histories. Import stores the address and its statistics without indexing transactions; use Sync transactions or Find related transactions later to index it."
    }
}
fn preset_owner(preset: &ImportAddressOwner) -> (Option<OwnerKind>, Option<i64>, Option<i64>) {
    match preset.kind {
        CatalogKind::Exchange => (Some(OwnerKind::Exchange), Some(preset.id), None),
        CatalogKind::Wallet => (Some(OwnerKind::Wallet), None, Some(preset.id)),
    }
}
fn dialog_title(modifying: bool, preset: Option<&ImportAddressOwner>) -> String {
    if modifying {
        "Modify address".to_string()
    } else if let Some(preset) = preset {
        format!("Import address to {}", preset.name)
    } else {
        "Import Address".to_string()
    }
}
fn owner_field_label(kind: CatalogKind) -> &'static str {
    match kind {
        CatalogKind::Exchange => "Exchange",
        CatalogKind::Wallet => "Wallet",
    }
}
fn skip_button_label(loading: Option<AddressIndexingMode>) -> &'static str {
    if loading == Some(AddressIndexingMode::Skip) {
        "Importing..."
    } else {
        "Import"
    }
}
fn index_button_label(loading: Option<AddressIndexingMode>) -> &'static str {
    if loading == Some(AddressIndexingMode::Index) {
        "Importing and indexing..."
    } else {
        "Import and index"
    }
}
fn save_button_label(loading: Option<AddressIndexingMode>) -> &'static str {
    if loading.is_some() {
        "Saving..."
    } else {
        "Save changes"
    }
}
/// Toast for a finished import, including the indexing outcome.
pub(crate) fn import_result_toast(result: &AddressImportResult) -> (ToastKind, String) {
    let imported = format_address(&result.address.address);
    if result.indexing == AddressIndexingMode::Skip {
        let message = if result.address.exchange_id.is_some() {
            format!(
                "Imported {imported} without indexing transactions. \
                 Use Find related transactions to build related history later."
            )
        } else {
            format!(
                "Imported {imported} without indexing transactions. \
                 Use Sync transactions to index them later."
            )
        };
        return (ToastKind::Success, message);
    }
    if let Some(error) = &result.sync_error {
        (
            ToastKind::Error,
            format!(
                "Imported {imported}, but transaction indexing failed: {error}. \
                 Use the sync action to retry.",
            ),
        )
    } else if result.address.tx_index_rate_limited {
        (
            ToastKind::Info,
            format!(
                "Imported {imported}. Transaction indexing paused on the mempool rate limit; \
                 use the sync action to resume from where it stopped.",
            ),
        )
    } else {
        (ToastKind::Success, format!("Imported {imported}."))
    }
}
fn import_address(
    mut address: Signal<String>,
    draft: ImportDraft,
    mut loading: Signal<Option<AddressIndexingMode>>,
    mut toast: Toast,
    on_imported: EventHandler<AddressImportResult>,
    address_value: String,
    indexing: AddressIndexingMode,
) {
    if loading.read().is_some() {
        return;
    }
    loading.set(Some(indexing));
    address.set(address_value.clone());
    spawn(async move {
        match crate::api::addresses::save_address_api(
            address_value,
            Some(draft.description),
            draft.exchange_id,
            draft.wallet_id,
            indexing,
        )
        .await
        {
            Ok(AddressSaveOutcome::Imported(result)) => {
                loading.set(None);
                on_imported.call(*result);
            }
            Ok(AddressSaveOutcome::Duplicate) => {
                loading.set(None);
                toast.error("This address is already stored. Use its edit action to modify it.");
            }
            Err(error) => {
                loading.set(None);
                toast.error(format!("Could not import address: {error}"));
            }
        }
    });
}
fn update_address(
    draft: ImportDraft,
    mut loading: Signal<Option<AddressIndexingMode>>,
    mut toast: Toast,
    on_updated: EventHandler<StoredAddress>,
    address_value: String,
) {
    if loading.read().is_some() {
        return;
    }
    loading.set(Some(AddressIndexingMode::Index));
    spawn(async move {
        match crate::api::addresses::update_address_api(
            address_value,
            Some(draft.description),
            draft.exchange_id,
            draft.wallet_id,
        )
        .await
        {
            Ok(updated) => {
                loading.set(None);
                on_updated.call(updated);
            }
            Err(error) => {
                loading.set(None);
                toast.error(format!("Could not update the address: {error}"));
            }
        }
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    fn owner(kind: CatalogKind) -> ImportAddressOwner {
        ImportAddressOwner {
            kind,
            id: 7,
            name: "Example".to_string(),
        }
    }
    fn result(sync_error: Option<&str>, rate_limited: bool) -> AddressImportResult {
        AddressImportResult {
            address: StoredAddress {
                address: "bc1qtestaddress".to_string(),
                tx_index_rate_limited: rate_limited,
                ..StoredAddress::default()
            },
            sync_error: sync_error.map(str::to_string),
            indexing: AddressIndexingMode::Index,
        }
    }
    fn skipped_result(exchange_id: Option<i64>) -> AddressImportResult {
        AddressImportResult {
            address: StoredAddress {
                address: "bc1qtestaddress".to_string(),
                exchange_id,
                ..StoredAddress::default()
            },
            sync_error: None,
            indexing: AddressIndexingMode::Skip,
        }
    }
    #[test]
    fn preset_helpers_cover_both_catalog_kinds() {
        let exchange = owner(CatalogKind::Exchange);
        let wallet = owner(CatalogKind::Wallet);
        assert_eq!(
            preset_owner(&exchange),
            (Some(OwnerKind::Exchange), Some(7), None)
        );
        assert_eq!(
            preset_owner(&wallet),
            (Some(OwnerKind::Wallet), None, Some(7))
        );
        assert_eq!(
            dialog_title(false, Some(&exchange)),
            "Import address to Example"
        );
        assert_eq!(dialog_title(true, Some(&exchange)), "Modify address");
        assert_eq!(dialog_title(false, None), "Import Address");
        assert_eq!(owner_field_label(exchange.kind), "Exchange");
        assert_eq!(owner_field_label(wallet.kind), "Wallet");
    }
    #[test]
    fn locked_owner_applies_to_modify_mode_and_guidance_explains_the_lock() {
        let locked = owner(CatalogKind::Exchange);
        assert!(owner_locking(true, Some(&locked)));
        assert!(owner_locking(false, Some(&locked)));
        assert!(!owner_locking(true, None));
        let locked_copy = dialog_guidance(true, true);
        assert!(locked_copy.contains("description (label)"));
        assert!(locked_copy.contains("owner and statistics are untouched"));
        let editable = dialog_guidance(true, false);
        assert!(editable.contains("description or the owner"));
        assert!(editable.contains("indexed on-chain transactions"));
        let import_copy = dialog_guidance(false, false);
        assert!(import_copy.contains("imports the address and indexes its transactions"));
        assert!(import_copy.contains("without indexing transactions"));
        assert!(import_copy.contains("Sync transactions"));
    }
    #[test]
    fn import_actions_show_distinct_labels_and_loading_states() {
        assert_eq!(skip_button_label(None), "Import");
        assert_eq!(
            skip_button_label(Some(AddressIndexingMode::Skip)),
            "Importing..."
        );
        assert_eq!(
            skip_button_label(Some(AddressIndexingMode::Index)),
            "Import"
        );
        assert_eq!(index_button_label(None), "Import and index");
        assert_eq!(
            index_button_label(Some(AddressIndexingMode::Index)),
            "Importing and indexing..."
        );
        assert_eq!(
            index_button_label(Some(AddressIndexingMode::Skip)),
            "Import and index"
        );
        assert_eq!(save_button_label(None), "Save changes");
        assert_eq!(
            save_button_label(Some(AddressIndexingMode::Index)),
            "Saving..."
        );
        assert_eq!(
            save_button_label(Some(AddressIndexingMode::Skip)),
            "Saving..."
        );
    }
    #[test]
    fn skipped_import_toast_points_to_the_row_sync_action() {
        let (kind, message) = import_result_toast(&skipped_result(None));
        assert_eq!(kind, ToastKind::Success);
        assert!(message.contains("without indexing transactions"));
        assert!(message.contains("Sync transactions"));
        assert!(!message.contains("Find related transactions"));
        let (kind, message) = import_result_toast(&skipped_result(Some(7)));
        assert_eq!(kind, ToastKind::Success);
        assert!(message.contains("without indexing transactions"));
        assert!(message.contains("Find related transactions"));
        assert!(!message.contains("Sync transactions"));
    }
    #[test]
    fn import_toast_covers_every_indexing_outcome() {
        assert_eq!(
            import_result_toast(&result(None, false)).0,
            ToastKind::Success
        );
        assert_eq!(import_result_toast(&result(None, true)).0, ToastKind::Info);
        assert!(import_result_toast(&result(None, true))
            .1
            .contains("mempool rate limit"));
        assert_eq!(
            import_result_toast(&result(Some("node offline"), false)).0,
            ToastKind::Error
        );
        assert!(import_result_toast(&result(Some("node offline"), false))
            .1
            .contains("node offline"));
    }
}
