//! Screen navigation manifest: route, label, icon, group, and transition order.
//! `PRIMARY` and `SETTINGS` drive menu order and page-transition direction;
//! new, removed, or reordered destinations need manifest and test updates
//! only. Change transition policy solely in `PageTransition::between`.
use crate::app::Route;
use crate::components::IconName;
/// Top-level menu section a destination belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuGroup {
    Primary,
    Settings,
}
/// One navigable destination of the application shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    Addresses,
    FundsFlow,
    Exchanges,
    HistoricalPrices,
    SettingsGeneral,
    SettingsWalletTypes,
    SettingsExchangeTypes,
}
impl Destination {
    pub const PRIMARY: [Self; 3] = [Self::Addresses, Self::FundsFlow, Self::Exchanges];
    pub const SETTINGS: [Self; 4] = [
        Self::SettingsGeneral,
        Self::SettingsWalletTypes,
        Self::SettingsExchangeTypes,
        Self::HistoricalPrices,
    ];
    pub const fn menu_group(self) -> MenuGroup {
        match self {
            Self::Addresses | Self::FundsFlow | Self::Exchanges => MenuGroup::Primary,
            Self::HistoricalPrices
            | Self::SettingsGeneral
            | Self::SettingsWalletTypes
            | Self::SettingsExchangeTypes => MenuGroup::Settings,
        }
    }
    /// Position inside the destination's group array, or `None` if omitted.
    pub fn menu_position(self) -> Option<(MenuGroup, usize)> {
        let group = self.menu_group();
        let destinations: &[Self] = match group {
            MenuGroup::Primary => Self::PRIMARY.as_slice(),
            MenuGroup::Settings => Self::SETTINGS.as_slice(),
        };
        destinations
            .iter()
            .position(|destination| *destination == self)
            .map(|index| (group, index))
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::Addresses => "Addresses",
            Self::FundsFlow => "Funds Flow",
            Self::Exchanges => "Exchanges",
            Self::HistoricalPrices => "Historical Prices",
            Self::SettingsGeneral => "Settings",
            Self::SettingsWalletTypes => "Wallet Types",
            Self::SettingsExchangeTypes => "Exchange Types",
        }
    }
    pub const fn icon(self) -> IconName {
        match self {
            Self::Addresses => IconName::Addresses,
            Self::FundsFlow => IconName::Flowsheet,
            Self::Exchanges => IconName::Exchanges,
            Self::HistoricalPrices => IconName::Prices,
            Self::SettingsGeneral | Self::SettingsWalletTypes | Self::SettingsExchangeTypes => {
                IconName::Settings
            }
        }
    }
    pub const fn route(self) -> Route {
        match self {
            Self::Addresses => Route::Addresses {},
            Self::FundsFlow => Route::FundsFlow {},
            Self::Exchanges => Route::Exchanges {},
            Self::HistoricalPrices => Route::HistoricalPrices {},
            Self::SettingsGeneral => Route::SettingsGeneral {},
            Self::SettingsWalletTypes => Route::SettingsWalletTypes {},
            Self::SettingsExchangeTypes => Route::SettingsExchangeTypes {},
        }
    }
    pub const fn is_settings(self) -> bool {
        matches!(
            self,
            Self::SettingsGeneral
                | Self::SettingsWalletTypes
                | Self::SettingsExchangeTypes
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
            Route::SettingsWalletTypes {} => Some(Self::SettingsWalletTypes),
            Route::SettingsExchangeTypes {} => Some(Self::SettingsExchangeTypes),
        }
    }
}
/// Page animation chosen when navigating between two resolved destinations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)] // Names mirror the four reference transitions.
pub enum PageTransition {
    ScaleUpScaleUp,
    ScaleDownScaleDown,
    ScaleDownFromBottom,
    ScaleDownFromTop,
}
impl PageTransition {
    /// Direction-aware transition; `None` means the logical page is unchanged.
    pub fn between(from: Destination, to: Destination) -> Option<Self> {
        if from == to {
            return None;
        }
        let (from_group, from_index) = from.menu_position()?;
        let (to_group, to_index) = to.menu_position()?;
        match (from_group, to_group) {
            (MenuGroup::Primary, MenuGroup::Settings) => Some(Self::ScaleUpScaleUp),
            (MenuGroup::Settings, MenuGroup::Primary) => Some(Self::ScaleDownScaleDown),
            _ if to_index > from_index => Some(Self::ScaleDownFromBottom),
            _ => Some(Self::ScaleDownFromTop),
        }
    }
    pub const fn css_key(self) -> &'static str {
        match self {
            Self::ScaleUpScaleUp => "scale-up-scale-up",
            Self::ScaleDownScaleDown => "scale-down-scale-down",
            Self::ScaleDownFromBottom => "scale-down-from-bottom",
            Self::ScaleDownFromTop => "scale-down-from-top",
        }
    }
}
#[cfg(test)]
#[rustfmt::skip]
mod tests {
    use super::{Destination, MenuGroup, PageTransition};
    use crate::app::Route;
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
                Destination::SettingsWalletTypes,
                Destination::SettingsExchangeTypes,
                Destination::HistoricalPrices,
            ]
        );
    }
    #[test]
    fn funds_flow_uses_the_flowsheet_icon() {
        assert_eq!(Destination::FundsFlow.icon(), IconName::Flowsheet);
    }
    #[test]
    fn manifest_groups_and_positions_are_exhaustive() {
        let listed = Destination::PRIMARY.into_iter().chain(Destination::SETTINGS).collect::<Vec<_>>();
        let all = [
            Destination::Addresses, Destination::FundsFlow, Destination::Exchanges,
            Destination::SettingsGeneral, Destination::SettingsWalletTypes,
            Destination::SettingsExchangeTypes, Destination::HistoricalPrices,
        ];
        assert_eq!(listed, all);
        let groups = [(MenuGroup::Primary, &Destination::PRIMARY[..]), (MenuGroup::Settings, &Destination::SETTINGS[..])];
        for (group, destinations) in groups {
            for (index, destination) in destinations.iter().enumerate() {
                assert_eq!(destination.menu_group(), group);
                assert_eq!(destination.menu_position(), Some((group, index)));
            }
        }
    }
    #[test]
    fn transitions_follow_manifest_groups_and_order() {
        for from in Destination::PRIMARY {
            for to in Destination::SETTINGS {
                assert_eq!(PageTransition::between(from, to), Some(PageTransition::ScaleUpScaleUp));
                assert_eq!(PageTransition::between(to, from), Some(PageTransition::ScaleDownScaleDown));
            }
        }
        for group in [&Destination::PRIMARY[..], &Destination::SETTINGS[..]] {
            for (from_index, from) in group.iter().enumerate() {
                for (to_index, to) in group.iter().enumerate() {
                    let expected = (from_index != to_index).then_some(
                        if to_index > from_index { PageTransition::ScaleDownFromBottom } else { PageTransition::ScaleDownFromTop },
                    );
                    assert_eq!(PageTransition::between(*from, *to), expected);
                }
            }
        }
        assert_eq!(Destination::HistoricalPrices.menu_group(), MenuGroup::Settings);
        let last_two = (Destination::SettingsExchangeTypes, Destination::HistoricalPrices);
        assert_eq!(PageTransition::between(last_two.0, last_two.1), Some(PageTransition::ScaleDownFromBottom));
        assert_eq!(PageTransition::between(last_two.1, last_two.0), Some(PageTransition::ScaleDownFromTop));
    }
    #[test]
    fn exchange_detail_query_changes_are_not_transitions() {
        let detail = |transaction_id| Route::ExchangeAccountDetail { account_id: 7, transaction_id };
        for route in [detail(None), detail(Some("tx-1".into()))] {
            assert_eq!(Destination::from_route(&route), Some(Destination::Exchanges));
        }
        assert_eq!(PageTransition::between(Destination::Exchanges, Destination::Exchanges), None);
    }
    #[test]
    fn transition_css_keys_match_animation_names() {
        let expected = [
            ("scale-up-scale-up", PageTransition::ScaleUpScaleUp),
            ("scale-down-scale-down", PageTransition::ScaleDownScaleDown),
            ("scale-down-from-bottom", PageTransition::ScaleDownFromBottom),
            ("scale-down-from-top", PageTransition::ScaleDownFromTop),
        ];
        for (key, transition) in expected { assert_eq!(transition.css_key(), key); }
    }
}
