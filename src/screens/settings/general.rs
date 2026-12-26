use crate::api::settings::{save_navigation_position_api, save_theme_api};
use crate::components::{
    persist_privacy_mode, use_interface_settings, use_privacy_mode, use_toast,
    BackendSettingsSection, Checkbox, DataSettingsSection, EncryptionSettings,
    InterfaceSettingsContext, PageHeader, SecuritySettingsSection, Toast,
};
use crate::domain::interface_settings::NavigationPosition;
use crate::domain::theme::{ThemeMode, ThemePalette, ThemePreference};
use dioxus::prelude::*;
/// Settings: theme, navigation, backend, data, encryption, and security policy.
#[component]
pub fn SettingsGeneral() -> Element {
    let toast = use_toast();
    let theme = use_context::<Signal<ThemePreference>>();
    let saving = use_signal(|| false);
    let interface_settings = use_interface_settings();
    let privacy = use_privacy_mode();
    let navigation_saving = use_signal(|| false);
    rsx! {
        PageHeader { title: "Settings".to_string() }
        div { class: "md3-settings-grid",
            section { class: "md3-settings-section md3-settings-span",
                div { class: "md3-settings-grid",
                    div {
                        div {
                            h3 { class: "text-title-medium leading-title-medium text-on-surface",
                                "Theme"
                            }
                            p { class: "text-body-medium text-on-surface-variant",
                                "Choose a Material 3 color palette and appearance. Your selection is saved automatically."
                            }
                        }
                        div { class: "md3-theme-controls",
                            ThemePaletteSelect {
                                value: theme().palette,
                                disabled: *saving.read(),
                                on_select: move |palette| {
                                    let next = ThemePreference {
                                        palette,
                                        ..theme()
                                    };
                                    persist_theme(theme, saving, toast, next);
                                },
                            }
                            div {
                                class: "md3-chip-group",
                                role: "group",
                                aria_label: "Appearance mode",
                                for mode in ThemeMode::ALL {
                                    button {
                                        r#type: "button",
                                        class: if theme().mode == mode { "md3-chip md3-chip-selected" } else { "md3-chip" },
                                        aria_pressed: (theme().mode == mode).to_string(),
                                        disabled: *saving.read(),
                                        onclick: move |_| {
                                            let next = ThemePreference { mode, ..theme() };
                                            persist_theme(theme, saving, toast, next);
                                        },
                                        "{mode.label()}"
                                    }
                                }
                            }
                        }
                    }
                    div {
                        div {
                            h3 { class: "text-title-medium leading-title-medium text-on-surface",
                                "Navigation"
                            }
                            p { class: "text-body-medium text-on-surface-variant",
                                "Choose where primary navigation appears on tablet and wider windows. Auto switches to the side panel on wide windows; phones always use the menu button and drawer."
                            }
                        }
                        div {
                            class: "md3-chip-group",
                            role: "group",
                            aria_label: "Navigation position",
                            for position in NavigationPosition::ALL {
                                button {
                                    r#type: "button",
                                    class: if interface_settings.get().navigation_position == position { "md3-chip md3-chip-selected" } else { "md3-chip" },
                                    aria_pressed: (interface_settings.get().navigation_position == position).to_string(),
                                    disabled: *navigation_saving.read(),
                                    onclick: move |_| {
                                        persist_navigation_position(
                                            interface_settings,
                                            navigation_saving,
                                            toast,
                                            position,
                                        );
                                    },
                                    "{position.label()}"
                                }
                            }
                        }
                    }
                    div {
                        div {
                            h3 { class: "text-title-medium leading-title-medium text-on-surface",
                                "Privacy"
                            }
                            p { class: "text-body-medium text-on-surface-variant",
                                "Blur monetary values and money-derived percentages on this device. Activate a blurred value to reveal it. Counts, dates, and editable inputs stay visible."
                            }
                        }
                        div {
                            Checkbox {
                                checked: privacy.enabled(),
                                label: Some("Privacy mode".to_string()),
                                on_change: move |enabled| {
                                    persist_privacy_mode(privacy, toast, enabled);
                                },
                            }
                        }
                    }
                }
            }
            div { class: "md3-settings-pair",
                BackendSettingsSection {}
                section { class: "md3-settings-section", EncryptionSettings {} }
            }
            DataSettingsSection {}
            SecuritySettingsSection {}
        }
    }
}
/// Compact palette picker. A native `<option>` cannot render the palette
/// swatches, so the trigger and its listbox show each palette's swatch and
/// name instead. Kept local until a second screen needs the control.
#[component]
fn ThemePaletteSelect(
    value: ThemePalette,
    #[props(default)] disabled: bool,
    on_select: EventHandler<ThemePalette>,
) -> Element {
    let mut open = use_signal(|| false);
    rsx! {
        div {
            class: "md3-select md3-settings-control",
            onkeydown: move |event| {
                if event.key() == Key::Escape {
                    open.set(false);
                }
            },
            button {
                r#type: "button",
                class: "md3-select-trigger",
                aria_haspopup: "listbox",
                aria_expanded: open().to_string(),
                aria_controls: "theme-palette-options",
                aria_label: "Theme palette",
                disabled,
                onclick: move |_| open.set(!open()),
                span { class: "md3-theme-swatch md3-theme-swatch-{value}" }
                span { class: "md3-select-value", "{value.label()}" }
                span { class: "md3-select-chevron", aria_hidden: "true", "⌄" }
            }
            if open() {
                div {
                    class: "md3-select-scrim",
                    role: "presentation",
                    onclick: move |_| open.set(false),
                }
                div {
                    id: "theme-palette-options",
                    class: "md3-select-menu",
                    role: "listbox",
                    aria_label: "Theme palette",
                    onclick: move |event| event.stop_propagation(),
                    for palette in ThemePalette::ALL {
                        button {
                            r#type: "button",
                            class: "md3-select-option",
                            role: "option",
                            aria_selected: (palette == value).to_string(),
                            onclick: move |_| {
                                open.set(false);
                                on_select.call(palette);
                            },
                            span { class: "md3-theme-swatch md3-theme-swatch-{palette}" }
                            span { class: "md3-select-value", "{palette.label()}" }
                            if palette == value {
                                span {
                                    class: "md3-select-check",
                                    aria_hidden: "true",
                                    "✓"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
/// Apply the new navigation placement immediately, then persist it. If the
/// write fails, restore the previous value so the shell never presents an
/// uncommitted position as saved.
fn persist_navigation_position(
    interface_settings: InterfaceSettingsContext,
    mut saving: Signal<bool>,
    mut toast: Toast,
    position: NavigationPosition,
) {
    let previous = interface_settings.get();
    if previous.navigation_position == position {
        return;
    }
    let mut next = previous;
    next.navigation_position = position;
    interface_settings.set(next);
    saving.set(true);
    spawn(async move {
        match save_navigation_position_api(position).await {
            Ok(()) => toast.success(format!("Navigation position set to {}.", position.label())),
            Err(error) => {
                interface_settings.set(previous);
                toast
                    .error(
                        format!(
                            "Could not save the navigation position: {error}. The previous value was restored.",
                        ),
                    );
            }
        }
        saving.set(false);
    });
}
/// Apply the new preference immediately, then persist it. If the write fails,
/// restore the previous preference so the UI never presents an uncommitted
/// theme as saved. Controls are disabled while the save is in flight so rapid
/// clicks cannot leave the database with an older value than the UI.
fn persist_theme(
    mut theme: Signal<ThemePreference>,
    mut saving: Signal<bool>,
    mut toast: Toast,
    next: ThemePreference,
) {
    let previous = theme();
    theme.set(next);
    saving.set(true);
    spawn(async move {
        match save_theme_api(next).await {
            Ok(()) => toast.success("Theme saved."),
            Err(error) => {
                theme.set(previous);
                toast.error(format!(
                    "Could not save theme: {error}. The previous theme was restored.",
                ));
            }
        }
        saving.set(false);
    });
}
