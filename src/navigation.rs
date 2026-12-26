//! Screen navigation manifest: route, label, and icon in one place.
use crate::app::Route;
use crate::components::IconName;
/// One navigable destination of the application shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    Addresses,
    FundsFlow,
    Exchanges,
    HistoricalPrices,
    SettingsGeneral,
    SettingsWalletProviders,
    SettingsExchangeProviders,
}
impl Destination {
    pub const PRIMARY: [Self; 3] = [Self::Addresses, Self::FundsFlow, Self::Exchanges];
    pub const SETTINGS: [Self; 4] = [
        Self::SettingsGeneral,
        Self::SettingsWalletProviders,
        Self::SettingsExchangeProviders,
        Self::HistoricalPrices,
    ];
    pub const fn label(self) -> &'static str {
        match self {
            Self::Addresses => "Addresses",
            Self::FundsFlow => "Funds Flow",
            Self::Exchanges => "Exchanges",
            Self::HistoricalPrices => "Historical Prices",
            Self::SettingsGeneral => "Settings",
            Self::SettingsWalletProviders => "Wallet Providers",
            Self::SettingsExchangeProviders => "Exchange Providers",
        }
    }
    pub const fn icon(self) -> IconName {
        match self {
            Self::Addresses => IconName::Addresses,
            Self::FundsFlow => IconName::Flowsheet,
            Self::Exchanges => IconName::Exchanges,
            Self::HistoricalPrices => IconName::Prices,
            Self::SettingsGeneral
            | Self::SettingsWalletProviders
            | Self::SettingsExchangeProviders => IconName::Settings,
        }
    }
    pub const fn route(self) -> Route {
        match self {
            Self::Addresses => Route::Addresses {},
            Self::FundsFlow => Route::FundsFlow {},
            Self::Exchanges => Route::Exchanges {},
            Self::HistoricalPrices => Route::HistoricalPrices {},
            Self::SettingsGeneral => Route::SettingsGeneral {},
            Self::SettingsWalletProviders => Route::SettingsWalletProviders {},
            Self::SettingsExchangeProviders => Route::SettingsExchangeProviders {},
        }
    }
    pub const fn is_settings(self) -> bool {
        matches!(
            self,
            Self::SettingsGeneral
                | Self::SettingsWalletProviders
                | Self::SettingsExchangeProviders
                | Self::HistoricalPrices
        )
    }
    /// Destination whose navigation entry is active for `route`.
    pub fn from_route(route: &Route) -> Option<Self> {
        match route {
            Route::Addresses {} => Some(Self::Addresses),
            Route::FundsFlow {} => Some(Self::FundsFlow),
            Route::Exchanges {} | Route::ExchangeAccountDetail { .. } => Some(Self::Exchanges),
            Route::HistoricalPrices {} => Some(Self::HistoricalPrices),
            Route::SettingsGeneral {} => Some(Self::SettingsGeneral),
            Route::SettingsWalletProviders {} => Some(Self::SettingsWalletProviders),
            Route::SettingsExchangeProviders {} => Some(Self::SettingsExchangeProviders),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::Destination;
    use crate::components::IconName;
    use std::collections::HashSet;
    #[test]
    fn every_destination_has_a_unique_label() {
        let labels = Destination::PRIMARY
            .into_iter()
            .chain(Destination::SETTINGS)
            .map(Destination::label)
            .collect::<HashSet<_>>();
        assert_eq!(labels.len(), 7);
    }
    #[test]
    fn primary_navigation_excludes_historical_prices() {
        assert_eq!(
            Destination::PRIMARY,
            [
                Destination::Addresses,
                Destination::FundsFlow,
                Destination::Exchanges,
            ]
        );
    }
    #[test]
    fn settings_navigation_ends_with_historical_prices() {
        assert_eq!(
            Destination::SETTINGS,
            [
                Destination::SettingsGeneral,
                Destination::SettingsWalletProviders,
                Destination::SettingsExchangeProviders,
                Destination::HistoricalPrices,
            ]
        );
    }
    #[test]
    fn provider_destinations_use_provider_labels() {
        assert_eq!(
            Destination::SettingsWalletProviders.label(),
            "Wallet Providers"
        );
        assert_eq!(
            Destination::SettingsExchangeProviders.label(),
            "Exchange Providers"
        );
    }
    #[test]
    fn funds_flow_uses_the_flowsheet_icon() {
        assert_eq!(Destination::FundsFlow.icon(), IconName::Flowsheet);
    }
}
