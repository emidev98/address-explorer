//! App-wide interface preferences.
//!
//! The persisted values live in the `setting` key/value table. A missing or
//! malformed row always falls back to [`InterfaceSettings::default`], so a
//! fresh database does not need a dedicated migration.
use crate::domain::table::TablePageSizes;
use serde::{Deserialize, Serialize};
/// Where the application shell places its primary navigation on wide screens.
///
/// Every variant uses the compact top bar and slide-in drawer on phones. The
/// difference starts at the tablet breakpoint: [`Self::Side`] shows the side
/// panel from 48 rem, while [`Self::Auto`] keeps the top app bar until 64 rem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum NavigationPosition {
    /// Responsive: top app bar on tablets, side panel on wide windows.
    #[default]
    Auto,
    /// Always use the top app bar on tablet and wider windows.
    Top,
    /// Use the side panel on tablet and wider windows.
    Side,
}
impl NavigationPosition {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Top, Self::Side];
    /// Stable value used in SQLite and in the shell's `data-nav-position`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Top => "top",
            Self::Side => "side",
        }
    }
    /// User-facing option name.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Top => "Top app bar",
            Self::Side => "Side navigation",
        }
    }
    /// Parse a value previously written by [`Self::as_str`].
    #[cfg_attr(not(feature = "server"), allow(dead_code))]
    pub fn from_value(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|position| position.as_str() == value)
    }
}
/// Card view of the Addresses chart: the holdings treemap or the price trend
/// with transaction-activity markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AddressesChartView {
    /// Aggregated coins by address.
    #[default]
    Holdings,
    /// Stored BTC price and transaction activity.
    Activity,
}
impl AddressesChartView {
    pub const ALL: [Self; 2] = [Self::Holdings, Self::Activity];
    /// Stable value used in SQLite.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Holdings => "holdings",
            Self::Activity => "activity",
        }
    }
    /// The other chart view.
    pub const fn toggled(self) -> Self {
        match self {
            Self::Holdings => Self::Activity,
            Self::Activity => Self::Holdings,
        }
    }
    /// Label of the swap action that leaves this view.
    pub const fn swap_label(self) -> &'static str {
        match self {
            Self::Holdings => "Show BTC price and transaction activity",
            Self::Activity => "Show aggregated coins by address",
        }
    }
    /// Parse a value previously written by [`Self::as_str`].
    #[cfg_attr(not(feature = "server"), allow(dead_code))]
    pub fn from_value(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|view| view.as_str() == value)
    }
}
/// Presentation preferences shared by the application shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterfaceSettings {
    /// Primary-navigation placement on tablet and wider screens.
    #[serde(default)]
    pub navigation_position: NavigationPosition,
    /// Whether the persistent side panel is compressed into an icon rail.
    #[serde(default)]
    pub side_nav_collapsed: bool,
    /// Last chart view selected on the Addresses screen.
    #[serde(default)]
    pub addresses_chart_view: AddressesChartView,
    /// Ask before destructive actions that remove related data.
    #[serde(default = "default_confirm_destructive_actions")]
    pub confirm_destructive_actions: bool,
    /// Per-screen/table rows-per-page preferences.
    #[serde(default)]
    pub table_page_sizes: TablePageSizes,
}
fn default_confirm_destructive_actions() -> bool {
    true
}
impl Default for InterfaceSettings {
    fn default() -> Self {
        Self {
            navigation_position: NavigationPosition::Auto,
            side_nav_collapsed: false,
            addresses_chart_view: AddressesChartView::Holdings,
            confirm_destructive_actions: true,
            table_page_sizes: TablePageSizes::default(),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_are_auto_navigation_expanded_side_panel_and_holdings() {
        let settings = InterfaceSettings::default();
        assert_eq!(settings.navigation_position, NavigationPosition::Auto);
        assert!(!settings.side_nav_collapsed);
        assert_eq!(settings.addresses_chart_view, AddressesChartView::Holdings);
        assert!(settings.confirm_destructive_actions);
    }
    #[test]
    fn navigation_position_values_round_trip() {
        for position in NavigationPosition::ALL {
            assert_eq!(
                NavigationPosition::from_value(position.as_str()),
                Some(position),
            );
        }
        assert_eq!(NavigationPosition::from_value("unknown"), None);
    }
    #[test]
    fn navigation_position_labels_are_user_facing() {
        assert_eq!(NavigationPosition::Auto.label(), "Auto");
        assert_eq!(NavigationPosition::Top.label(), "Top app bar");
        assert_eq!(NavigationPosition::Side.label(), "Side navigation");
    }
    #[test]
    fn addresses_chart_view_values_round_trip_and_toggle() {
        for view in AddressesChartView::ALL {
            assert_eq!(AddressesChartView::from_value(view.as_str()), Some(view),);
            assert_ne!(view.toggled(), view);
            assert_eq!(view.toggled().toggled(), view);
        }
        assert_eq!(AddressesChartView::from_value("unknown"), None);
    }
    #[test]
    fn addresses_chart_view_swap_labels_name_the_other_view() {
        assert_eq!(
            AddressesChartView::Holdings.swap_label(),
            "Show BTC price and transaction activity",
        );
        assert_eq!(
            AddressesChartView::Activity.swap_label(),
            "Show aggregated coins by address",
        );
    }
    #[test]
    fn missing_serialized_addresses_chart_view_defaults_to_holdings() {
        let settings: InterfaceSettings =
            serde_json::from_str(r#"{"show_date_range_support":true}"#).unwrap(); // allow-unwrap: test setup.
        assert_eq!(settings.addresses_chart_view, AddressesChartView::Holdings);
    }
    #[test]
    fn table_page_sizes_default_and_round_trip_through_json() {
        let table = crate::domain::table::TableId::ExchangeTransactions;
        let size = crate::domain::table::TablePageSize::OneHundred;
        let mut settings = InterfaceSettings::default();
        for id in crate::domain::table::TableId::ALL {
            assert_eq!(
                settings.table_page_sizes.get(id),
                crate::domain::table::TablePageSize::Ten,
            );
        }
        settings.table_page_sizes.set(table, size);
        let encoded = serde_json::to_string(&settings).unwrap(); // allow-unwrap: test setup.
        let decoded: InterfaceSettings = serde_json::from_str(&encoded).unwrap(); // allow-unwrap: test setup.
        assert_eq!(decoded.table_page_sizes.get(table), size);
        let legacy: InterfaceSettings =
            serde_json::from_str(r#"{"navigation_position":"top"}"#).unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            legacy.table_page_sizes.get(table),
            crate::domain::table::TablePageSize::Ten,
        );
    }
    #[test]
    fn missing_serialized_navigation_position_defaults_to_auto() {
        let settings: InterfaceSettings =
            serde_json::from_str(r#"{"show_date_range_support":true}"#).unwrap();
        assert_eq!(settings.navigation_position, NavigationPosition::Auto);
        assert!(!settings.side_nav_collapsed);
        assert!(settings.confirm_destructive_actions);
    }
}
