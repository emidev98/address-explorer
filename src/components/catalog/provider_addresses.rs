//! Lazy provider address list with shared label editing and confirmed removal.
use crate::api::addresses::delete_addresses_api;
use crate::api::catalogs::list_catalog_provider_addresses_api;
use crate::components::format::format_address;
use crate::components::{
    use_interface_settings, use_toast, AddressEditData, ConfirmDialog, Icon, IconName,
    ImportAddressDialog, ImportAddressDialogMode, ImportAddressOwner, Toast,
};
use crate::domain::address::{AddressBulkTarget, AddressScope, StoredAddress};
use crate::domain::catalog::CatalogKind;
use dioxus::prelude::*;

#[component]
pub fn ProviderAddressesSubrow(
    kind: CatalogKind,
    provider_id: i64,
    provider_name: String,
    on_changed: EventHandler<()>,
) -> Element {
    let toast = use_toast();
    let confirm_destructive = use_interface_settings().get().confirm_destructive_actions;
    let clipboard_text = use_signal(|| Option::<String>::None);
    let revision = use_signal(|| 0u32);
    let mut edit_target = use_signal(|| Option::<StoredAddress>::None);
    let mut pending_delete = use_signal(|| Option::<StoredAddress>::None);
    let mut addresses = use_resource(move || {
        let _revision = revision();
        async move {
            list_catalog_provider_addresses_api(kind.as_str().to_string(), provider_id)
                .await
                .map_err(|error| error.to_string())
        }
    });
    let content = match addresses() {
        None => rsx! {
            p { class: "md3-provider-address-state", "Loading addresses..." }
        },
        Some(Err(error)) => rsx! {
            div { class: "md3-provider-address-error",
                p { class: "md3-provider-address-state md3-settings-error",
                    "Could not load addresses: {error}"
                }
                button {
                    r#type: "button",
                    class: "md3-button-text",
                    onclick: move |_| addresses.restart(),
                    "Retry"
                }
            }
        },
        Some(Ok(list)) if list.is_empty() => rsx! {
            p { class: "md3-provider-address-state", "No addresses assigned to this provider." }
        },
        Some(Ok(list)) => rsx! {
            ul { class: "md3-provider-address-list",
                for address in list {
                    {
                        let short = format_address(&address.address);
                        let label = address
                            .description
                            .as_deref()
                            .filter(|value| !value.trim().is_empty())
                            .unwrap_or("—");
                        let edit_address = address.clone();
                        let remove_address_target = address.clone();
                        rsx! {
                            li { class: "md3-provider-address-item",
                                div { class: "md3-provider-address-info",
                                    span { class: "md3-provider-address-label", "{label}" }
                                    span {
                                        class: "md3-provider-address-value",
                                        title: "{address.address}",
                                        "{short}"
                                    }
                                }
                                div { class: "md3-table-actions",
                                    button {
                                        r#type: "button",
                                        class: "md3-icon-button",
                                        title: "Edit label",
                                        aria_label: "Edit label for {short}",
                                        onclick: move |_| edit_target.set(Some(edit_address.clone())),
                                        Icon { name: IconName::Edit, size: 20 }
                                    }
                                    button {
                                        r#type: "button",
                                        class: "md3-icon-button md3-icon-button-danger",
                                        title: "Remove address",
                                        aria_label: "Remove {short}",
                                        onclick: move |_| {
                                            start_address_removal(
                                                remove_address_target.clone(),
                                                confirm_destructive,
                                                pending_delete,
                                                toast,
                                                revision,
                                                on_changed,
                                            );
                                        },
                                        Icon { name: IconName::Delete, size: 20 }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        },
    };
    rsx! {
        {content}
        if let Some(target) = edit_target() {
            ImportAddressDialog {
                clipboard_text,
                mode: ImportAddressDialogMode::Modify(AddressEditData {
                    address: target.address.clone(),
                    description: target.description.clone(),
                    scope: match kind {
                        CatalogKind::Exchange => AddressScope::Exchange {
                            id: provider_id,
                            name: Some(provider_name.clone()),
                            brand_color: None,
                        },
                        CatalogKind::Wallet => AddressScope::Wallet {
                            id: provider_id,
                            name: Some(provider_name.clone()),
                            brand_color: None,
                        },
                    },
                }),
                locked_owner: Some(ImportAddressOwner {
                    kind,
                    id: provider_id,
                    name: provider_name.clone(),
                }),
                on_close: move |_| edit_target.set(None),
                on_imported: move |_| {},
                on_updated: move |updated: StoredAddress| {
                    edit_target.set(None);
                    let mut toast = toast;
                    toast.success(format!(
                        "Address {} updated.",
                        format_address(&updated.address)
                    ));
                    let mut revision = revision;
                    revision.set(revision() + 1);
                    on_changed.call(());
                },
            }
        }
        if pending_delete().is_some() {
            ConfirmDialog {
                title: "Remove address".to_string(),
                message: pending_delete()
                    .map(|target| removal_confirmation_message(&target.address))
                    .unwrap_or_default(),
                confirm_text: "Yes, remove".to_string(),
                cancel_text: "Cancel".to_string(),
                on_cancel: move |_| pending_delete.set(None),
                on_confirm: move |_| {
                    if let Some(address) = pending_delete() {
                        pending_delete.set(None);
                        remove_address(address, toast, revision, on_changed);
                    }
                },
            }
        }
    }
}

fn removal_confirmation_message(address: &str) -> String {
    format!(
        "Are you sure you want to remove {}?",
        format_address(address)
    )
}

fn start_address_removal(
    address: StoredAddress,
    confirm_destructive: bool,
    mut pending_delete: Signal<Option<StoredAddress>>,
    toast: Toast,
    revision: Signal<u32>,
    on_changed: EventHandler<()>,
) {
    if confirm_destructive {
        pending_delete.set(Some(address));
    } else {
        remove_address(address, toast, revision, on_changed);
    }
}

fn remove_address(
    address: StoredAddress,
    mut toast: Toast,
    mut revision: Signal<u32>,
    on_changed: EventHandler<()>,
) {
    spawn(async move {
        let short = format_address(&address.address);
        match delete_addresses_api(AddressBulkTarget::Selection {
            addresses: vec![address.address],
        })
        .await
        {
            Ok(0) => toast.error("No addresses were found to remove."),
            Ok(_) => toast.success(format!("Address {short} removed successfully!")),
            Err(error) => toast.error(format!("Could not remove address {short}: {error}")),
        }
        revision.set(revision() + 1);
        on_changed.call(());
    });
}

#[cfg(test)]
mod tests {
    use super::removal_confirmation_message;

    #[test]
    fn removal_confirmation_uses_the_shortened_address() {
        let address = "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq";
        assert_eq!(
            removal_confirmation_message(address),
            "Are you sure you want to remove bc1qar...5mdq?"
        );
    }
}
