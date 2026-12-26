//! Copyable transaction hashes for exchange tables.
use super::clipboard::write_clipboard_text;
use super::format::format_tx_hash;
use super::toast::{use_toast, Toast};
use dioxus::prelude::*;

/// Return the original hash when it contains a non-whitespace value.
pub(crate) fn non_empty_tx_hash(hash: Option<&str>) -> Option<&str> {
    hash.filter(|value| !value.trim().is_empty())
}

/// Render a shortened transaction hash that copies its full value when clicked.
#[component]
pub fn TxHashButton(hash: Option<String>) -> Element {
    let toast = use_toast();
    let Some(full_hash) = non_empty_tx_hash(hash.as_deref()).map(str::to_owned) else {
        return rsx! { "-" };
    };
    let display = format_tx_hash(&full_hash);
    let display_label = display.clone();
    let copy_value = full_hash;
    let aria_label = format!("Copy transaction hash {display}");
    rsx! {
        button {
            r#type: "button",
            class: "md3-table-copy-address",
            title: "Copy transaction hash",
            aria_label: "{aria_label}",
            onclick: move |event| {
                event.stop_propagation();
                copy_transaction_hash(toast, copy_value.clone(), display_label.clone());
            },
            "{display}"
        }
    }
}

fn copy_transaction_hash(mut toast: Toast, hash: String, display: String) {
    spawn(async move {
        match write_clipboard_text(&hash).await {
            Ok(()) => {
                toast.success(format!("Transaction hash {display} copied to clipboard!"));
            }
            Err(error) => toast.error(format!("Could not copy the transaction hash: {error}")),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::non_empty_tx_hash;

    #[test]
    fn absent_empty_and_whitespace_hashes_are_not_copyable() {
        assert_eq!(non_empty_tx_hash(None), None);
        assert_eq!(non_empty_tx_hash(Some("")), None);
        assert_eq!(non_empty_tx_hash(Some(" \t\n")), None);
        assert_eq!(non_empty_tx_hash(Some("abc")), Some("abc"));
    }
}
