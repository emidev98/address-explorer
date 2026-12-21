//! Encryption gate and settings UI shared by every backend.
//!
//! Every backend requires a password before any database data is served. The
//! gate therefore renders a blocking setup screen on first run, an unlock
//! screen while locked, and the application only while unlocked. The opening
//! screen covers only the first status check, and a failed check shows a retry
//! screen instead of polling silently.

use crate::api::encryption::{
    change_encryption_password_api, get_encryption_status_api, lock_encryption_api,
    reset_encrypted_database_api, save_encryption_idle_timeout_api, setup_encryption_api,
    touch_encryption_api, unlock_encryption_api,
};
use crate::api::session::session_status_api;
use crate::app::App;
use crate::components::theme::apply as apply_theme;
use crate::components::{use_toast, BackendSettingsSection, Checkbox, Modal};
use crate::domain::encryption::{EncryptionStatus, IdleTimeout};
use crate::domain::theme::ThemePreference;
use dioxus::prelude::*;

/// Status signal shared by the vault gate and the settings block.
#[derive(Clone, Copy)]
pub struct EncryptionContext {
    pub status: Signal<Option<EncryptionStatus>>,
    pub needs_unlock: Signal<bool>,
}

pub fn use_encryption() -> EncryptionContext {
    use_context()
}

/// Root gate: nothing that reads database data mounts until a password is set
/// and the vault is unlocked.
#[component]
pub fn VaultGate(#[props(default)] generation: u32) -> Element {
    let mut status = use_signal(|| Option::<EncryptionStatus>::None);
    let mut needs_unlock = use_signal(|| false);
    let mut error = use_signal(|| Option::<String>::None);
    let mut checked = use_signal(|| false);
    let mut retrying = use_signal(|| false);
    use_context_provider(|| EncryptionContext {
        status,
        needs_unlock,
    });

    use_future(move || async move {
        loop {
            refresh_gate(status, needs_unlock, error).await;
            checked.set(true);
            sleep_ms(30_000).await;
        }
    });

    // Only user input extends the inactivity timer. Background status polling
    // must never keep the vault open.
    use_future(move || async move {
        let mut eval = document::eval(
            r#"
            let last = 0;
            const mark = () => {
                const now = Date.now();
                if (now - last < 5000) return;
                last = now;
                dioxus.send(now);
            };
            for (const name of ['pointerdown', 'keydown', 'wheel', 'touchstart', 'scroll']) {
                window.addEventListener(name, mark, { passive: true });
            }
            "#,
        );
        while eval.recv::<f64>().await.is_ok() {
            let active = !needs_unlock()
                && matches!(
                    &*status.read(),
                    Some(value) if value.configured && !value.locked
                );
            if active {
                let _ = touch_encryption_api().await;
            }
        }
    });

    // A backend change asks for a reload. Mobile and debug desktop remount the
    // root instead of restarting, so reset the gate here and check the newly
    // selected backend; dropping the current screen also closes its dialogs.
    let mut applied_generation = use_signal(|| generation);
    use_effect(use_reactive((&generation,), move |(generation,)| {
        if applied_generation() == generation {
            return;
        }
        applied_generation.set(generation);
        status.set(None);
        checked.set(false);
        error.set(None);
        needs_unlock.set(false);
        retrying.set(false);
        spawn(async move {
            refresh_gate(status, needs_unlock, error).await;
            checked.set(true);
        });
    }));

    let current = status.read().clone();
    match current {
        None if !*checked.read() => rsx! {
            div {
                class: "md3-screen",
                style: "display: flex; min-height: 100vh; align-items: center; justify-content: center;",
                div { role: "status", aria_live: "polite",
                    h1 { class: "text-headline-small", "Opening Address Explorer" }
                    p { class: "text-body-medium text-on-surface-variant",
                        "Checking the active database…"
                    }
                }
            }
        },
        None => rsx! {
            div {
                class: "md3-screen",
                style: "display: flex; min-height: 100vh; align-items: center; justify-content: center; padding: 1.5rem;",
                div { style: "max-width: 42rem;",
                    h1 { class: "text-headline-small", "Address Explorer could not start" }
                    p { class: "text-body-medium text-on-surface-variant",
                        "The encryption status of the active database could not be read."
                    }
                    if let Some(message) = error() {
                        p {
                            class: "text-body-medium",
                            style: "color: var(--md-sys-color-error);",
                            role: "alert",
                            "{message}"
                        }
                    }
                    div { class: "md3-chip-group",
                        button {
                            r#type: "button",
                            class: "md3-button-filled",
                            disabled: *retrying.read(),
                            onclick: move |_| {
                                if *retrying.read() {
                                    return;
                                }
                                retrying.set(true);
                                spawn(async move {
                                    refresh_gate(status, needs_unlock, error).await;
                                    retrying.set(false);
                                });
                            },
                            if *retrying.read() {
                                "Retrying…"
                            } else {
                                "Retry"
                            }
                        }
                    }
                }
            }
        },
        Some(value) if !value.configured => rsx! {
            SetupScreen { on_done: move |saved| status.set(Some(saved)) }
        },
        Some(value) if value.locked || needs_unlock() => rsx! {
            UnlockScreen {
                on_refresh: move |_| {
                    spawn(async move {
                        refresh_gate(status, needs_unlock, error).await;
                    });
                },
            }
        },
        Some(_) => rsx! {
            App { key: "{generation}" }
        },
    }
}

/// Read the active backend's encryption state and the session that guards it.
async fn refresh_gate(
    mut status: Signal<Option<EncryptionStatus>>,
    mut needs_unlock: Signal<bool>,
    mut error: Signal<Option<String>>,
) {
    match get_encryption_status_api().await {
        Ok(value) => {
            if value.configured && !value.locked {
                match session_status_api().await {
                    Ok(()) => {
                        needs_unlock.set(false);
                        error.set(None);
                    }
                    Err(failure) => {
                        needs_unlock.set(true);
                        error.set(Some(failure.to_string()));
                    }
                }
            } else {
                needs_unlock.set(false);
                error.set(None);
            }
            status.set(Some(value));
        }
        Err(failure) => {
            error.set(Some(failure.to_string()));
            eprintln!("failed to load encryption status: {failure}");
        }
    }
}

#[component]
fn UnlockScreen(on_refresh: EventHandler<()>) -> Element {
    let context = use_encryption();
    let mut status = context.status;
    let mut needs_unlock = context.needs_unlock;
    // A network server refuses to reset a locked vault; only its host CLI can.
    let network_server = status
        .read()
        .as_ref()
        .is_some_and(|status| status.server_capped);
    let mut password = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| Option::<String>::None);
    let mut reset_open = use_signal(|| false);
    let mut backend_open = use_signal(|| false);
    use_effect(|| apply_theme(ThemePreference::default()));

    let submit = EventHandler::new(move |_: ()| {
        if *busy.read() || password().is_empty() {
            return;
        }
        let password_value = password();
        password.set(String::new());
        busy.set(true);
        spawn(async move {
            match unlock_encryption_api(password_value.into()).await {
                Ok(saved) => {
                    needs_unlock.set(false);
                    status.set(Some(saved.status));
                }
                Err(failure) => error.set(Some(failure.to_string())),
            }
            busy.set(false);
        });
    });

    rsx! {
        div {
            class: "md3-screen",
            style: "min-height: 100vh; align-items: center; justify-content: center; padding: 1.5rem;",
            section {
                class: "md3-settings-section",
                style: "width: 100%; max-width: 32rem;",
                div {
                    h1 { class: "text-headline-small", "Database locked" }
                    p { class: "text-body-medium text-on-surface-variant",
                        "Enter the password to decrypt the database and start a new session."
                    }
                }
                div { class: "md3-settings-field",
                    label {
                        class: "text-body-medium text-on-surface-variant",
                        r#for: "vault-password",
                        "Password"
                    }
                    div { class: "md3-text-field",
                        input {
                            id: "vault-password",
                            class: "md3-input",
                            r#type: "password",
                            autocomplete: "current-password",
                            autofocus: true,
                            value: "{password}",
                            disabled: *busy.read(),
                            oninput: move |event| password.set(event.value()),
                            onkeydown: move |event| {
                                if event.key() == Key::Enter {
                                    submit.call(());
                                }
                            },
                        }
                    }
                }
                if let Some(message) = error() {
                    p {
                        class: "text-body-small",
                        style: "color: var(--md-sys-color-error);",
                        role: "alert",
                        "{message}"
                    }
                }
                div { class: "md3-chip-group",
                    style: "justify-content: space-between;",
                    button {
                        r#type: "button",
                        class: "md3-button-filled",
                        disabled: *busy.read() || password().is_empty(),
                        onclick: move |_| submit.call(()),
                        if *busy.read() {
                            "Unlocking…"
                        } else {
                            "Unlock"
                        }
                    }
                    button {
                        r#type: "button",
                        class: "md3-button-text",
                        disabled: *busy.read(),
                        onclick: move |_| reset_open.set(true),
                        "Forgot password?"
                    }
                    if crate::backend::settings_section_available() {
                        button {
                            r#type: "button",
                            class: "md3-button-outlined",
                            disabled: *busy.read(),
                            onclick: move |_| backend_open.set(true),
                            "Change backend"
                        }
                    }
                }
            }
        }
        if reset_open() {
            ResetEncryptedDialog {
                network_server,
                on_done: move |saved| {
                    reset_open.set(false);
                    status.set(Some(saved));
                },
                on_cancel: move |_| reset_open.set(false),
            }
        }
        if backend_open() {
            ChangeBackendDialog {
                on_close: move |_| {
                    backend_open.set(false);
                    on_refresh.call(());
                },
            }
        }
    }
}

/// Reuse the Settings backend chooser on the unlocked gate so a locked vault
/// can still pick another server or the local database.
#[component]
fn ChangeBackendDialog(on_close: EventHandler<()>) -> Element {
    rsx! {
        Modal {
            title: "Switch backend",
            title_id: "vault-backend-title",
            on_close: move |_| on_close.call(()),
            p { class: "text-body-medium text-on-surface-variant",
                "Pick another Address Explorer server or the bundled local database. The unlock screen then returns for the selected backend."
            }
            BackendSettingsSection { in_dialog: true }
            div { class: "md3-dialog-actions",
                button {
                    r#type: "button",
                    class: "md3-button-text",
                    onclick: move |_| on_close.call(()),
                    "Close"
                }
            }
        }
    }
}

#[component]
fn ResetEncryptedDialog(
    #[props(default)] network_server: bool,
    on_done: EventHandler<EncryptionStatus>,
    on_cancel: EventHandler<()>,
) -> Element {
    let mut confirmation = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| Option::<String>::None);
    let done = on_done;

    let submit = EventHandler::new(move |_: ()| {
        if *busy.read() || confirmation().trim() != "ERASE" {
            return;
        }
        busy.set(true);
        spawn(async move {
            match reset_encrypted_database_api(confirmation()).await {
                Ok(saved) => done.call(saved.status),
                Err(failure) => error.set(Some(failure.to_string())),
            }
            busy.set(false);
        });
    });

    rsx! {
        Modal {
            title: if network_server { "Reset on the server host".to_string() } else { "Erase encrypted database".to_string() },
            title_id: "vault-reset-title",
            dismissible: !*busy.read(),
            on_close: move |_| on_cancel.call(()),
            if network_server {
                p { class: "text-body-medium text-on-surface-variant",
                    "The password cannot be recovered. On the server host run `address-explorer reset-vault` and type ERASE. The command erases the encrypted database and the server returns to the setup screen."
                }
                div { class: "md3-dialog-actions",
                    button {
                        r#type: "button",
                        class: "md3-button-filled",
                        onclick: move |_| on_cancel.call(()),
                        "Close"
                    }
                }
            } else {
                p { class: "text-body-medium text-on-surface-variant",
                    "The password cannot be recovered. This permanently erases the encrypted database. Address Explorer then asks for a new password and starts with an empty database."
                }
                label {
                    class: "text-body-medium text-on-surface-variant",
                    r#for: "vault-reset-confirm",
                    "Type ERASE to confirm"
                }
                div { class: "md3-text-field",
                    input {
                        id: "vault-reset-confirm",
                        class: "md3-input",
                        r#type: "text",
                        value: "{confirmation}",
                        disabled: *busy.read(),
                        oninput: move |event| confirmation.set(event.value()),
                    }
                }
                if let Some(message) = error() {
                    p {
                        style: "color: var(--md-sys-color-error);",
                        role: "alert",
                        "{message}"
                    }
                }
                div { class: "md3-dialog-actions",
                    button {
                        r#type: "button",
                        class: "md3-button-text",
                        disabled: *busy.read(),
                        onclick: move |_| on_cancel.call(()),
                        "Cancel"
                    }
                    button {
                        r#type: "button",
                        class: "md3-button-filled",
                        disabled: *busy.read() || confirmation().trim() != "ERASE",
                        onclick: move |_| submit.call(()),
                        if *busy.read() {
                            "Erasing…"
                        } else {
                            "Erase database"
                        }
                    }
                }
            }
        }
    }
}

/// Blocking first-run screen: a password is mandatory on every backend.
#[component]
fn SetupScreen(on_done: EventHandler<EncryptionStatus>) -> Element {
    let mut password = use_signal(String::new);
    let mut confirmation = use_signal(String::new);
    let mut acknowledged = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| Option::<String>::None);
    let done = on_done;
    use_effect(|| apply_theme(ThemePreference::default()));

    let submit = EventHandler::new(move |_: ()| {
        if *busy.read()
            || password().is_empty()
            || password() != confirmation()
            || !*acknowledged.read()
        {
            return;
        }
        let password_value = password();
        password.set(String::new());
        confirmation.set(String::new());
        busy.set(true);
        spawn(async move {
            match setup_encryption_api(password_value.into()).await {
                Ok(saved) => done.call(saved.status),
                Err(failure) => error.set(Some(failure.to_string())),
            }
            busy.set(false);
        });
    });

    rsx! {
        div {
            class: "md3-screen",
            style: "min-height: 100vh; align-items: center; justify-content: center; padding: 1.5rem;",
            section {
                class: "md3-settings-section",
                style: "width: 100%; max-width: 32rem;",
                div {
                    h1 { class: "text-headline-small", "Create a database password" }
                    p { class: "text-body-medium text-on-surface-variant",
                        "Address Explorer encrypts the active database. This password locks and unlocks it on every launch, and starts the remote session when the database is served by a network server. It is never stored."
                    }
                    p { class: "text-body-small text-on-surface-variant",
                        "Use at least 12 characters; the current Security policy may require more. If you forget the password, the encrypted data cannot be recovered."
                    }
                }
                label {
                    class: "text-body-medium text-on-surface-variant",
                    r#for: "vault-new-password",
                    "Password"
                }
                div { class: "md3-text-field",
                    input {
                        id: "vault-new-password",
                        class: "md3-input",
                        r#type: "password",
                        autocomplete: "new-password",
                        autofocus: true,
                        value: "{password}",
                        disabled: *busy.read(),
                        oninput: move |event| password.set(event.value()),
                    }
                }
                label {
                    class: "text-body-medium text-on-surface-variant",
                    r#for: "vault-confirm-password",
                    "Confirm password"
                }
                div { class: "md3-text-field",
                    input {
                        id: "vault-confirm-password",
                        class: "md3-input",
                        r#type: "password",
                        autocomplete: "new-password",
                        value: "{confirmation}",
                        disabled: *busy.read(),
                        oninput: move |event| confirmation.set(event.value()),
                        onkeydown: move |event| {
                            if event.key() == Key::Enter {
                                submit.call(());
                            }
                        },
                    }
                }
                Checkbox {
                    checked: *acknowledged.read(),
                    disabled: *busy.read(),
                    label: "I understand that losing this password means the encrypted data cannot be recovered."
                        .to_string(),
                    on_change: move |checked| acknowledged.set(checked),
                }
                if !password().is_empty() && password() != confirmation() {
                    p {
                        class: "text-body-small",
                        style: "color: var(--md-sys-color-error);",
                        role: "alert",
                        "The passwords do not match."
                    }
                }
                if let Some(message) = error() {
                    p {
                        style: "color: var(--md-sys-color-error);",
                        role: "alert",
                        "{message}"
                    }
                }
                div { class: "md3-chip-group",
                    button {
                        r#type: "button",
                        class: "md3-button-filled",
                        disabled: *busy.read()
                                                                            || password().is_empty()
                                                                            || password() != confirmation()
                            || !*acknowledged.read(),
                        onclick: move |_| submit.call(()),
                        if *busy.read() {
                            "Creating…"
                        } else {
                            "Create password"
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn ChangePasswordDialog(
    on_done: EventHandler<EncryptionStatus>,
    on_cancel: EventHandler<()>,
) -> Element {
    let mut current = use_signal(String::new);
    let mut new_password = use_signal(String::new);
    let mut confirmation = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| Option::<String>::None);
    let done = on_done;

    let submit = EventHandler::new(move |_: ()| {
        if *busy.read()
            || current().is_empty()
            || new_password().is_empty()
            || new_password() != confirmation()
        {
            return;
        }
        let current_value = current();
        let new_value = new_password();
        busy.set(true);
        let mut current_field = current;
        let mut new_password_field = new_password;
        let mut confirmation_field = confirmation;
        spawn(async move {
            match change_encryption_password_api(current_value.into(), new_value.into()).await {
                Ok(saved) => {
                    current_field.set(String::new());
                    new_password_field.set(String::new());
                    confirmation_field.set(String::new());
                    done.call(saved.status);
                }
                Err(failure) => error.set(Some(failure.to_string())),
            }
            busy.set(false);
        });
    });

    rsx! {
        Modal {
            title: "Change password",
            title_id: "vault-change-title",
            dismissible: !*busy.read(),
            on_close: move |_| on_cancel.call(()),
            p { class: "text-body-medium text-on-surface-variant",
                "The database will be re-encrypted with the new password. Use at least 12 characters unless the Security policy requires more. The old password stops working immediately."
            }
            label {
                class: "text-body-medium text-on-surface-variant",
                r#for: "vault-current-password",
                "Current password"
            }
            div { class: "md3-text-field",
                input {
                    id: "vault-current-password",
                    class: "md3-input",
                    r#type: "password",
                    autocomplete: "current-password",
                    autofocus: true,
                    value: "{current}",
                    disabled: *busy.read(),
                    oninput: move |event| current.set(event.value()),
                }
            }
            label {
                class: "text-body-medium text-on-surface-variant",
                r#for: "vault-change-new",
                "New password"
            }
            div { class: "md3-text-field",
                input {
                    id: "vault-change-new",
                    class: "md3-input",
                    r#type: "password",
                    autocomplete: "new-password",
                    value: "{new_password}",
                    disabled: *busy.read(),
                    oninput: move |event| new_password.set(event.value()),
                }
            }
            label {
                class: "text-body-medium text-on-surface-variant",
                r#for: "vault-change-confirm",
                "Confirm new password"
            }
            div { class: "md3-text-field",
                input {
                    id: "vault-change-confirm",
                    class: "md3-input",
                    r#type: "password",
                    autocomplete: "new-password",
                    value: "{confirmation}",
                    disabled: *busy.read(),
                    oninput: move |event| confirmation.set(event.value()),
                }
            }
            if let Some(message) = error() {
                p { style: "color: var(--md-sys-color-error);", role: "alert", "{message}" }
            }
            div { class: "md3-dialog-actions",
                button {
                    r#type: "button",
                    class: "md3-button-text",
                    disabled: *busy.read(),
                    onclick: move |_| on_cancel.call(()),
                    "Cancel"
                }
                button {
                    r#type: "button",
                    class: "md3-button-filled",
                    disabled: *busy.read()
                                                                || current().is_empty()
                                                                || new_password().is_empty()
                        || new_password() != confirmation(),
                    onclick: move |_| submit.call(()),
                    if *busy.read() {
                        "Changing…"
                    } else {
                        "Change password"
                    }
                }
            }
        }
    }
}

/// Encryption controls shown as their own section in Settings → Database encryption.
#[component]
pub fn EncryptionSettings() -> Element {
    let context = use_encryption();
    let mut status_signal = context.status;
    let status = status_signal.read().clone();
    let toast = use_toast();
    let mut change_open = use_signal(|| false);
    let mut saving = use_signal(|| false);

    let Some(current) = status else {
        return rsx! {
            p { class: "text-body-small text-on-surface-variant", "Loading encryption status…" }
        };
    };

    let server_capped = current.server_capped;
    let select_timeout = move |event: FormEvent| {
        let Some(next) = IdleTimeout::from_value(&event.value()) else {
            return;
        };
        if *saving.read() {
            return;
        }
        saving.set(true);
        let mut toast = toast;
        spawn(async move {
            match save_encryption_idle_timeout_api(next).await {
                Ok(saved) => {
                    status_signal.set(Some(saved));
                    toast.success("Inactivity timeout saved.");
                }
                Err(failure) => {
                    toast.error(format!("Could not save the inactivity timeout: {failure}"));
                }
            }
            saving.set(false);
        });
    };

    let lock_now = move |_| {
        if *saving.read() {
            return;
        }
        saving.set(true);
        let mut toast = toast;
        spawn(async move {
            match lock_encryption_api().await {
                Ok(saved) => {
                    crate::backend::clear_session_token();
                    status_signal.set(Some(saved));
                    toast.success("Database locked.");
                }
                Err(failure) => toast.error(format!("Could not lock the database: {failure}")),
            }
            saving.set(false);
        });
    };

    rsx! {
        div {
            h3 { class: "text-title-medium leading-title-medium text-on-surface",
                "Database encryption"
            }
            p { class: "text-body-medium text-on-surface-variant",
                "The active database is encrypted at rest. The password is never stored; losing it requires erasing the encrypted data."
            }
            p {
                class: "text-body-small text-on-surface-variant",
                role: "status",
                aria_live: "polite",
                "Encryption is on."
            }
        }
        div { class: "md3-settings-field",
            label {
                class: "text-body-medium text-on-surface-variant",
                r#for: "encryption-idle-timeout",
                "Lock after inactivity"
            }
            div { class: "md3-text-field md3-settings-control",
                select {
                    id: "encryption-idle-timeout",
                    class: "md3-input",
                    value: "{current.idle_timeout.as_str()}",
                    disabled: *saving.read(),
                    onchange: select_timeout,
                    for timeout in IdleTimeout::ALL
                        .into_iter()
                        .filter(|timeout| !server_capped || timeout.is_server_allowed())
                    {
                        option {
                            value: "{timeout.as_str()}",
                            selected: current.idle_timeout == timeout,
                            "{timeout.label()}"
                        }
                    }
                }
            }
            p { class: "text-body-small text-on-surface-variant",
                if server_capped {
                    "Locks the database and ends the remote session. A network server allows at most one hour."
                } else {
                    "Locks the database and ends any remote session of this database."
                }
            }
        }
        div { class: "md3-chip-group",
            button {
                r#type: "button",
                class: "md3-button-outlined",
                disabled: *saving.read(),
                onclick: move |_| change_open.set(true),
                "Change password"
            }
            button {
                r#type: "button",
                class: "md3-button-outlined",
                disabled: *saving.read(),
                onclick: lock_now,
                "Lock now"
            }
        }
        if change_open() {
            ChangePasswordDialog {
                on_done: move |saved| {
                    change_open.set(false);
                    status_signal.set(Some(saved));
                },
                on_cancel: move |_| change_open.set(false),
            }
        }
    }
}

async fn sleep_ms(milliseconds: u32) {
    let script = format!("setTimeout(() => dioxus.send(true), {milliseconds})");
    let mut eval = document::eval(&script);
    let _ = eval.recv::<bool>().await;
}
