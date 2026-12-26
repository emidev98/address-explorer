//! App-wide visual privacy for financial values.
//!
//! The mode is presentation-only: values stay in the page for copy and
//! assistive technology, while CSS blur hides them from sight. Text values
//! reveal one at a time on deliberate activation; charts mask their labels in
//! their own option builders.
use super::toast::Toast;
use dioxus::prelude::*;
/// Shared privacy-mode state, provided once above the vault gate.
#[derive(Clone, Copy)]
pub struct PrivacyMode {
    enabled: Signal<bool>,
    generation: Signal<u64>,
}
impl PrivacyMode {
    pub(crate) fn new(enabled: Signal<bool>, generation: Signal<u64>) -> Self {
        Self {
            enabled,
            generation,
        }
    }
    /// Whether financial values should be obscured.
    pub fn enabled(self) -> bool {
        (self.enabled)()
    }
    /// Monotonic mode generation so revealed values reset without a flash.
    pub(crate) fn generation(self) -> u64 {
        (self.generation)()
    }
    /// Apply the preference immediately, then persist it locally. A failed
    /// write keeps the chosen session value rather than exposing values.
    pub fn set(self, enabled: bool) -> Result<(), String> {
        if self.enabled() == enabled {
            return crate::privacy_preference::save(enabled);
        }
        let mut state = self.enabled;
        state.set(enabled);
        let mut generation = self.generation;
        generation.set(generation().wrapping_add(1));
        crate::privacy_preference::save(enabled)
    }
}
/// Access the app-wide privacy-mode state.
pub fn use_privacy_mode() -> PrivacyMode {
    use_context()
}
/// Toggle privacy mode and report a persistence failure without reversing the
/// user's choice for the current session.
pub fn persist_privacy_mode(mode: PrivacyMode, mut toast: Toast, enabled: bool) {
    if let Err(error) = mode.set(enabled) {
        toast.error(format!(
            "Privacy mode is {} for this session, but the preference could not be saved: {error}",
            if enabled { "on" } else { "off" },
        ));
    }
}
/// One piece of read-only text, marked as plain or financially private.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextPart {
    Plain(String),
    Private(String),
}
impl TextPart {
    pub fn plain(text: impl Into<String>) -> Self {
        Self::Plain(text.into())
    }
    pub fn private(text: impl Into<String>) -> Self {
        Self::Private(text.into())
    }
}
/// Render a mixed plain/private value. Only private segments receive the blur
/// and disclosure control; plain segments keep counts, dates, and labels clear.
#[component]
pub fn ProtectedText(
    parts: Vec<TextPart>,
    #[props(default)] class: String,
    #[props(default = true)] revealable: bool,
) -> Element {
    rsx! {
        span { class,
            for part in parts {
                {
                    match part {
                        TextPart::Plain(text) => rsx! { "{text}" },
                        TextPart::Private(text) => rsx! {
                            PrivateValue { text, revealable }
                        },
                    }
                }
            }
        }
    }
}
/// A read-only financial value. While privacy mode is on, the text is blurred;
/// activating it reveals only this value until focus leaves, Escape is pressed,
/// or the mode changes. Non-revealable values stay blurred for transient
/// surfaces such as tooltips and dropdown options.
#[component]
pub fn PrivateValue(
    text: String,
    #[props(default)] class: String,
    #[props(default = true)] revealable: bool,
) -> Element {
    let privacy = use_privacy_mode();
    let generation = privacy.generation();
    let mut revealed = use_signal(|| (0u64, false));
    if !privacy.enabled() {
        return rsx! { "{text}" };
    }
    if !revealable {
        return rsx! {
            span { class: if class.is_empty() { "md3-private-static".to_string() } else { format!("md3-private-static {class}") },
                span { class: "md3-private-text", "{text}" }
            }
        };
    }
    let state = revealed();
    let revealed_now = state.0 == generation && state.1;
    let mut classes = String::from("md3-private-value");
    if revealed_now {
        classes.push_str(" md3-private-revealed");
    }
    if !class.trim().is_empty() {
        classes.push(' ');
        classes.push_str(class.trim());
    }
    rsx! {
        button {
            r#type: "button",
            class: "{classes}",
            aria_pressed: revealed_now.to_string(),
            title: if revealed_now { "Hide value" } else { "Reveal value" },
            onclick: move |event| {
                event.stop_propagation();
                let current = privacy.generation();
                let state = revealed();
                let open = state.0 == current && state.1;
                revealed.set((current, !open));
            },
            onkeydown: move |event| {
                if event.key() == Key::Escape {
                    event.stop_propagation();
                    revealed.set((privacy.generation(), false));
                }
            },
            onblur: move |_| revealed.set((privacy.generation(), false)),
            span { class: "md3-private-text", "{text}" }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::TextPart;
    #[test]
    fn text_parts_preserve_plain_and_private_segments() {
        let text = TextPart::plain("Cost basis ");
        assert_eq!(text, TextPart::Plain("Cost basis ".to_string()));
        let value = TextPart::private("$10.00");
        assert_eq!(value, TextPart::Private("$10.00".to_string()));
    }
}
