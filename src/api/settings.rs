//! Settings endpoints.
#[cfg(feature = "server")]
use super::open_database;
#[cfg(feature = "server")]
use crate::application::settings;
use crate::domain::exchange::OnChainLinkScoringSettings;
use crate::domain::interface_settings::{
    AddressesChartView, InterfaceSettings, NavigationPosition,
};
use crate::domain::security_settings::SecuritySettings;
use crate::domain::table::{TableId, TablePageSize};
use crate::domain::theme::ThemePreference;
use dioxus::prelude::*;
/// Read the persisted theme preference.
#[server]
#[get("/api/settings/theme")]
pub async fn get_theme_api() -> Result<ThemePreference, ServerFnError> {
    remote_get!("/api/settings/theme", [], []);
    settings::load_theme(&open_database()?).map_err(|error| ServerFnError::new(error.to_string()))
}
/// Persist the selected theme preference.
#[server]
#[post("/api/settings/theme")]
pub async fn save_theme_api(preference: ThemePreference) -> Result<(), ServerFnError> {
    remote_post!("/api/settings/theme", [], [], [preference]);
    settings::save_theme(&open_database()?, &preference)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
/// Read the persisted default fiat currency, USD when never configured.
#[server]
#[get("/api/settings/default-fiat-currency")]
pub async fn get_default_fiat_currency_api() -> Result<String, ServerFnError> {
    remote_get!("/api/settings/default-fiat-currency", [], []);
    settings::load_default_fiat_currency(&open_database()?)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
/// Persist the default fiat currency, returning the normalized symbol.
#[server]
#[post("/api/settings/default-fiat-currency")]
pub async fn save_default_fiat_currency_api(symbol: String) -> Result<String, ServerFnError> {
    remote_post!("/api/settings/default-fiat-currency", [], [], [symbol]);
    settings::save_default_fiat_currency(&open_database()?, &symbol)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
#[server]
#[get("/api/settings/on-chain-link-scoring")]
pub async fn get_on_chain_link_scoring_api() -> Result<OnChainLinkScoringSettings, ServerFnError> {
    remote_get!("/api/settings/on-chain-link-scoring", [], []);
    settings::load_on_chain_link_scoring(&open_database()?)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
#[server]
#[post("/api/settings/confirm-destructive-actions")]
pub async fn save_confirm_destructive_actions_api(enabled: bool) -> Result<(), ServerFnError> {
    remote_post!(
        "/api/settings/confirm-destructive-actions",
        [],
        [],
        [enabled]
    );
    settings::save_confirm_destructive_actions(&open_database()?, enabled)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
#[server]
#[post("/api/settings/on-chain-link-scoring")]
pub async fn save_on_chain_link_scoring_api(
    settings: OnChainLinkScoringSettings,
) -> Result<OnChainLinkScoringSettings, ServerFnError> {
    remote_post!("/api/settings/on-chain-link-scoring", [], [], [settings]);
    settings::save_on_chain_link_scoring(&open_database()?, &settings)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
/// Read interface preferences such as the primary-navigation placement.
#[server]
#[get("/api/settings/interface")]
pub async fn get_interface_settings_api() -> Result<InterfaceSettings, ServerFnError> {
    remote_get!("/api/settings/interface", [], []);
    settings::load_interface_settings(&open_database()?)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
/// Persist the primary-navigation placement.
#[server]
#[post("/api/settings/navigation-position")]
pub async fn save_navigation_position_api(
    position: NavigationPosition,
) -> Result<(), ServerFnError> {
    remote_post!("/api/settings/navigation-position", [], [], [position]);
    settings::save_navigation_position(&open_database()?, position)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
/// Persist whether the side panel is compressed into an icon rail.
#[server]
#[post("/api/settings/side-nav-collapsed")]
pub async fn save_side_nav_collapsed_api(collapsed: bool) -> Result<(), ServerFnError> {
    remote_post!("/api/settings/side-nav-collapsed", [], [], [collapsed]);
    settings::save_side_nav_collapsed(&open_database()?, collapsed)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
/// Persist the last Addresses chart view.
#[server]
#[post("/api/settings/addresses-chart-view")]
pub async fn save_addresses_chart_view_api(view: AddressesChartView) -> Result<(), ServerFnError> {
    remote_post!("/api/settings/addresses-chart-view", [], [], [view]);
    settings::save_addresses_chart_view(&open_database()?, view)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
/// Persist one table's rows-per-page preference.
#[server]
#[post("/api/settings/table-page-size")]
pub async fn save_table_page_size_api(
    table: TableId,
    page_size: TablePageSize,
) -> Result<(), ServerFnError> {
    remote_post!("/api/settings/table-page-size", [], [], [table, page_size]);
    settings::save_table_page_size(&open_database()?, table, page_size)
        .map_err(|error| ServerFnError::new(error.to_string()))
}

/// Read the configurable security policy.
#[server]
#[get("/api/settings/security")]
pub async fn get_security_settings_api() -> Result<SecuritySettings, ServerFnError> {
    remote_get!("/api/settings/security", [], []);
    settings::load_security_settings(&open_database()?)
        .map_err(|error| ServerFnError::new(error.to_string()))
}

/// Validate and persist the security policy.
#[server]
#[post("/api/settings/security")]
pub async fn save_security_settings_api(
    settings_value: SecuritySettings,
) -> Result<SecuritySettings, ServerFnError> {
    remote_post!("/api/settings/security", [], [], [settings_value]);
    settings::save_security_settings(&open_database()?, &settings_value)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
