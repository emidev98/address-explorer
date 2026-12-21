//! Shared modal dialog shell.
use dioxus::prelude::*;
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT_MODAL_ID: AtomicU64 = AtomicU64::new(1);
fn next_modal_id() -> String {
    format!(
        "address-explorer-modal-{}",
        NEXT_MODAL_ID.fetch_add(1, Ordering::Relaxed)
    )
}
fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}
const MODAL_FOCUS_HELPERS_JS: &str = r#"
  const modalFocusTarget = (element) => {
    if (!element || typeof element.focus !== "function") return;
    try {
      element.focus({ preventScroll: true });
    } catch (_error) {
      element.focus();
    }
  };
  const modalFocusables = (dialog) => {
    const selector = [
      "a[href]",
      "area[href]",
      "button",
      "input:not([type='hidden'])",
      "select",
      "textarea",
      "iframe",
      "object",
      "embed",
      "[contenteditable='true']",
      "[tabindex]",
    ].join(",");
    return Array.from(dialog.querySelectorAll(selector)).filter((element) => {
      if (element.tabIndex < 0) return false;
      if (element.matches(":disabled")) return false;
      if (element.getAttribute("aria-hidden") === "true") return false;
      if (element.closest("[inert]")) return false;
      if (element.getClientRects().length === 0) return false;
      const style = window.getComputedStyle(element);
      return style.visibility !== "hidden" && style.display !== "none";
    });
  };
"#;
const MODAL_REMEMBER_TRIGGER_JS: &str = r#"
(() => {
  if (typeof document === "undefined" || typeof globalThis === "undefined") return;
  if (!globalThis.__addressExplorerModalFocus) {
    globalThis.__addressExplorerModalFocus = Object.create(null);
  }
  const active = document.activeElement;
  globalThis.__addressExplorerModalFocus[__MODAL_ID__] = {
    trigger: active && typeof active.focus === "function" ? active : null,
    dialog: null,
  };
})();
"#;
const MODAL_SETUP_FOCUS_JS: &str = r#"
(() => {
  if (typeof document === "undefined" || typeof globalThis === "undefined") return;
  __HELPERS__
  const dialog = document.getElementById(__MODAL_ID__);
  if (!dialog) return;
  if (!globalThis.__addressExplorerModalFocus) {
    globalThis.__addressExplorerModalFocus = Object.create(null);
  }
  const registry = globalThis.__addressExplorerModalFocus;
  let entry = registry[__MODAL_ID__];
  if (!entry) {
    entry = { trigger: null, dialog };
    registry[__MODAL_ID__] = entry;
  }
  entry.dialog = dialog;
  if (!entry.trigger) {
    const active = document.activeElement;
    if (active && !dialog.contains(active) && typeof active.focus === "function") {
      entry.trigger = active;
    }
  }
  const focusables = modalFocusables(dialog);
  modalFocusTarget(focusables.length > 0 ? focusables[0] : dialog);
})();
"#;
const MODAL_TRAP_FOCUS_JS: &str = r#"
(() => {
  if (typeof document === "undefined" || typeof globalThis === "undefined") return;
  __HELPERS__
  const registry = globalThis.__addressExplorerModalFocus;
  const entry = registry ? registry[__MODAL_ID__] : null;
  const dialog = entry && entry.dialog ? entry.dialog : document.getElementById(__MODAL_ID__);
  if (!dialog) return;
  const focusables = modalFocusables(dialog);
  if (focusables.length === 0) {
    modalFocusTarget(dialog);
    return;
  }
  const current = focusables.indexOf(document.activeElement);
  const next = __SHIFT__
    ? (current <= 0 ? focusables.length - 1 : current - 1)
    : (current < 0 || current >= focusables.length - 1 ? 0 : current + 1);
  modalFocusTarget(focusables[next]);
})();
"#;
const MODAL_RESTORE_FOCUS_JS: &str = r#"
(() => {
  if (typeof globalThis === "undefined") return;
  const registry = globalThis.__addressExplorerModalFocus;
  if (!registry) return;
  const entry = registry[__MODAL_ID__];
  if (!entry) return;
  delete registry[__MODAL_ID__];
  const trigger = entry.trigger;
  if (!trigger || typeof trigger.focus !== "function") return;
  const restore = () => {
    if (typeof document !== "undefined") {
      const active = document.activeElement;
      const focusInAnotherModal = Object.keys(registry).some((key) => {
        const other = registry[key];
        return other && other.dialog && active && other.dialog.contains(active);
      });
      if (focusInAnotherModal) return;
    }
    const connected = typeof trigger.isConnected === "boolean"
      ? trigger.isConnected
      : typeof document !== "undefined" && document.contains(trigger);
    if (!connected) return;
    try {
      trigger.focus({ preventScroll: true });
    } catch (_error) {
      trigger.focus();
    }
  };
  restore();
  setTimeout(restore, 0);
})();
"#;
fn remember_modal_trigger_script(modal_id: &str) -> String {
    MODAL_REMEMBER_TRIGGER_JS.replace("__MODAL_ID__", &json_string(modal_id))
}
fn setup_modal_focus_script(modal_id: &str) -> String {
    MODAL_SETUP_FOCUS_JS
        .replace("__HELPERS__", MODAL_FOCUS_HELPERS_JS)
        .replace("__MODAL_ID__", &json_string(modal_id))
}
fn trap_modal_focus_script(modal_id: &str, shift: bool) -> String {
    MODAL_TRAP_FOCUS_JS
        .replace("__HELPERS__", MODAL_FOCUS_HELPERS_JS)
        .replace("__MODAL_ID__", &json_string(modal_id))
        .replace("__SHIFT__", if shift { "true" } else { "false" })
}
fn restore_modal_focus_script(modal_id: &str) -> String {
    MODAL_RESTORE_FOCUS_JS.replace("__MODAL_ID__", &json_string(modal_id))
}
/// Modal scrim and dialog container. Dialogs render their form and actions as
/// children; the shell owns the scrim click, Escape handling, focus containment
/// and restoration, and ARIA roles.
#[component]
pub fn Modal(
    #[props(default)] title: Option<String>,
    #[props(default)] title_id: Option<String>,
    #[props(default)] aria_label: Option<String>,
    #[props(default = "dialog".to_string())] role: String,
    #[props(default)] class: String,
    #[props(default = true)] dismissible: bool,
    on_close: EventHandler<()>,
    #[props(default)] children: Element,
) -> Element {
    let modal_id = use_hook(|| {
        let modal_id = next_modal_id();
        document::eval(&remember_modal_trigger_script(&modal_id));
        modal_id
    });
    use_effect({
        let modal_id = modal_id.clone();
        move || {
            document::eval(&setup_modal_focus_script(&modal_id));
        }
    });
    use_drop({
        let modal_id = modal_id.clone();
        move || {
            document::eval(&restore_modal_focus_script(&modal_id));
        }
    });
    let key_modal_id = modal_id.clone();
    let dialog_class = if class.is_empty() {
        "md3-dialog".to_string()
    } else {
        format!("md3-dialog {class}")
    };
    rsx! {
        div {
            class: "md3-dialog-scrim",
            role: "presentation",
            onclick: move |_| {
                if dismissible {
                    on_close.call(());
                }
            },
            onkeydown: move |event| {
                if event.key() == Key::Tab {
                    event.prevent_default();
                    let shift = event.modifiers().contains(Modifiers::SHIFT);
                    document::eval(&trap_modal_focus_script(&key_modal_id, shift));
                } else if dismissible && event.key() == Key::Escape {
                    on_close.call(());
                }
            },
            div {
                id: "{modal_id}",
                class: dialog_class,
                tabindex: "-1",
                role,
                aria_modal: "true",
                aria_labelledby: title_id.clone(),
                aria_label,
                onclick: move |event| event.stop_propagation(),
                if let Some(title) = title {
                    h2 {
                        id: title_id.clone().unwrap_or_default(),
                        class: "text-headline-medium leading-headline-medium text-on-surface",
                        "{title}"
                    }
                }
                {children}
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modal_ids_are_unique() {
        assert_ne!(next_modal_id(), next_modal_id());
    }
    #[test]
    fn modal_scripts_embed_the_dialog_id_and_shift_direction() {
        let id = "modal-test\"dialog";
        let quoted = json_string(id);
        assert!(remember_modal_trigger_script(id).contains(&quoted));
        assert!(setup_modal_focus_script(id).contains(&quoted));
        assert!(restore_modal_focus_script(id).contains(&quoted));
        let forward = trap_modal_focus_script(id, false);
        let backward = trap_modal_focus_script(id, true);
        assert!(forward.contains("const next = false"));
        assert!(backward.contains("const next = true"));
        assert!(forward.contains(&quoted));
        assert!(backward.contains(&quoted));
    }
}
