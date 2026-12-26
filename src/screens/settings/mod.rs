//! Settings shell. Settings, Wallet Providers, and Exchange Providers are separate
//! routes selected from the Settings group in the application navigation (the
//! top app bar dropdown, side panel, or mobile drawer).
mod catalog;
mod general;
use crate::app::Route;
pub use catalog::{SettingsExchangeProviders, SettingsWalletProviders};
use dioxus::prelude::*;
pub use general::SettingsGeneral;
#[component]
pub fn SettingsLayout() -> Element {
    rsx! {
        section { id: "settings", class: "md3-screen", Outlet::<Route> {} }
    }
}
