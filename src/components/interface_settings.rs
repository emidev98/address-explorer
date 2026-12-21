//! Shared interface preferences loaded once by the application root.
//!
//! The Settings page updates the same signal every screen and shared component
//! reads, so preference changes take effect without another fetch.
use crate::domain::interface_settings::InterfaceSettings;
use dioxus::prelude::*;
/// App-wide interface preferences, provided once by the root component.
#[derive(Clone, Copy)]
pub struct InterfaceSettingsContext(pub Signal<InterfaceSettings>);
impl InterfaceSettingsContext {
    pub fn get(self) -> InterfaceSettings {
        self.0()
    }
    pub fn set(self, settings: InterfaceSettings) {
        let mut signal = self.0;
        signal.set(settings);
    }
}
/// Access the app-wide interface preferences.
pub fn use_interface_settings() -> InterfaceSettingsContext {
    use_context()
}
