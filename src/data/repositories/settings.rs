//! SQL access to the `setting` key/value table, holding the theme preference,
//! the default fiat currency, and interface preferences.
use crate::data::{Database, DatabaseError};
use crate::domain::encryption::IdleTimeout;
use crate::domain::exchange::OnChainLinkScoringSettings;
use crate::domain::interface_settings::{
    AddressesChartView, InterfaceSettings, NavigationPosition,
};
use crate::domain::price::USD_SYMBOL;
use crate::domain::table::{TableId, TablePageSize, TablePageSizes};
use crate::domain::theme::{ThemeMode, ThemePalette, ThemePreference};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
const PALETTE_KEY: &str = "theme";
const MODE_KEY: &str = "mode";
const DEFAULT_FIAT_CURRENCY_KEY: &str = "default_fiat_currency";
const CONFIRM_DESTRUCTIVE_KEY: &str = "confirm_destructive_actions";
const ON_CHAIN_SCORING_KEY: &str = "on_chain_link_scoring";
const NAVIGATION_POSITION_KEY: &str = "navigation_position";
const SIDE_NAV_COLLAPSED_KEY: &str = "side_nav_collapsed";
const ADDRESSES_CHART_VIEW_KEY: &str = "addresses_chart_view";
const ENCRYPTION_IDLE_TIMEOUT_KEY: &str = "encryption_idle_timeout";
const SECURITY_SETTINGS_KEY: &str = "security_settings";
/// Load the stored theme, falling back to defaults for missing or
/// unrecognized values.
pub fn load(database: &Database) -> Result<ThemePreference, DatabaseError> {
    let connection = database.connection()?;
    let palette = read_setting(&connection, PALETTE_KEY)?
        .and_then(|value| ThemePalette::from_value(&value))
        .unwrap_or_default();
    let mode = read_setting(&connection, MODE_KEY)?
        .and_then(|value| ThemeMode::from_value(&value))
        .unwrap_or_default();
    Ok(ThemePreference { palette, mode })
}
/// Store the palette and mode as one logical change.
pub fn save(database: &Database, preference: &ThemePreference) -> Result<(), DatabaseError> {
    let mut connection = database.connection()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    write_setting(&transaction, PALETTE_KEY, preference.palette.as_str())?;
    write_setting(&transaction, MODE_KEY, preference.mode.as_str())?;
    transaction.commit()?;
    Ok(())
}
/// Load the default fiat currency, falling back to USD when it was never
/// configured. The stored value is returned verbatim; symbol validation is a
/// service concern.
pub fn load_default_fiat_currency(database: &Database) -> Result<String, DatabaseError> {
    let connection = database.connection()?;
    Ok(read_setting(&connection, DEFAULT_FIAT_CURRENCY_KEY)?
        .unwrap_or_else(|| USD_SYMBOL.to_string()))
}
/// Store the default fiat currency.
pub fn save_default_fiat_currency(database: &Database, symbol: &str) -> Result<(), DatabaseError> {
    let connection = database.connection()?;
    write_setting(&connection, DEFAULT_FIAT_CURRENCY_KEY, symbol)
}
/// Load the on-chain matching weights and tolerances.
pub fn load_on_chain_link_scoring(
    database: &Database,
) -> Result<OnChainLinkScoringSettings, DatabaseError> {
    let connection = database.connection()?;
    Ok(read_setting(&connection, ON_CHAIN_SCORING_KEY)?
        .and_then(|value| serde_json::from_str::<OnChainLinkScoringSettings>(&value).ok())
        .unwrap_or_default()
        .normalized())
}
pub fn save_confirm_destructive_actions(
    database: &Database,
    enabled: bool,
) -> Result<(), DatabaseError> {
    let connection = database.connection()?;
    write_setting(
        &connection,
        CONFIRM_DESTRUCTIVE_KEY,
        if enabled { "true" } else { "false" },
    )
}
pub fn save_on_chain_link_scoring(
    database: &Database,
    settings: &OnChainLinkScoringSettings,
) -> Result<OnChainLinkScoringSettings, DatabaseError> {
    let settings = settings.normalized();
    let value =
        serde_json::to_string(&settings).map_err(|error| DatabaseError::new(error.to_string()))?;
    let connection = database.connection()?;
    write_setting(&connection, ON_CHAIN_SCORING_KEY, &value)?;
    Ok(settings)
}
/// Load interface preferences, falling back to their defaults for missing or
/// malformed values.
pub fn load_interface_settings(database: &Database) -> Result<InterfaceSettings, DatabaseError> {
    let connection = database.connection()?;
    let navigation_position = read_setting(&connection, NAVIGATION_POSITION_KEY)?
        .and_then(|value| NavigationPosition::from_value(&value))
        .unwrap_or_default();
    let side_nav_collapsed = read_setting(&connection, SIDE_NAV_COLLAPSED_KEY)?
        .and_then(|value| value.parse::<bool>().ok())
        .unwrap_or(false);
    let addresses_chart_view = read_setting(&connection, ADDRESSES_CHART_VIEW_KEY)?
        .and_then(|value| AddressesChartView::from_value(&value))
        .unwrap_or_default();
    let confirm_destructive_actions = read_setting(&connection, CONFIRM_DESTRUCTIVE_KEY)?
        .and_then(|value| value.parse::<bool>().ok())
        .unwrap_or(true);
    let table_page_sizes = load_table_page_sizes(&connection)?;
    Ok(InterfaceSettings {
        navigation_position,
        side_nav_collapsed,
        addresses_chart_view,
        confirm_destructive_actions,
        table_page_sizes,
    })
}
fn load_table_page_sizes(connection: &Connection) -> Result<TablePageSizes, DatabaseError> {
    let mut sizes = TablePageSizes::default();
    for table in TableId::ALL {
        let size = read_setting(connection, table.storage_key())?
            .and_then(|value| TablePageSize::from_value(&value))
            .unwrap_or_default();
        sizes.set(table, size);
    }
    Ok(sizes)
}
/// Persist one table's page size without touching the other tables' rows.
pub fn save_table_page_size(
    database: &Database,
    table: TableId,
    page_size: TablePageSize,
) -> Result<(), DatabaseError> {
    let connection = database.connection()?;
    write_setting(&connection, table.storage_key(), page_size.as_str())
}
/// Persist the primary-navigation placement.
pub fn save_navigation_position(
    database: &Database,
    position: NavigationPosition,
) -> Result<(), DatabaseError> {
    let connection = database.connection()?;
    write_setting(&connection, NAVIGATION_POSITION_KEY, position.as_str())
}
/// Persist whether the side panel is compressed into an icon rail.
pub fn save_side_nav_collapsed(database: &Database, collapsed: bool) -> Result<(), DatabaseError> {
    let connection = database.connection()?;
    write_setting(
        &connection,
        SIDE_NAV_COLLAPSED_KEY,
        if collapsed { "true" } else { "false" },
    )
}
/// Persist the last Addresses chart view.
pub fn save_addresses_chart_view(
    database: &Database,
    view: AddressesChartView,
) -> Result<(), DatabaseError> {
    let connection = database.connection()?;
    write_setting(&connection, ADDRESSES_CHART_VIEW_KEY, view.as_str())
}
/// Load the inactivity timeout, defaulting to one hour.
pub fn load_encryption_idle_timeout(database: &Database) -> Result<IdleTimeout, DatabaseError> {
    let connection = database.connection()?;
    Ok(read_setting(&connection, ENCRYPTION_IDLE_TIMEOUT_KEY)?
        .and_then(|value| IdleTimeout::from_value(&value))
        .unwrap_or_default())
}

/// Persist the inactivity timeout.
pub fn save_encryption_idle_timeout(
    database: &Database,
    timeout: IdleTimeout,
) -> Result<(), DatabaseError> {
    let connection = database.connection()?;
    write_setting(&connection, ENCRYPTION_IDLE_TIMEOUT_KEY, timeout.as_str())
}

/// Load the stored security policy. A missing or malformed row returns `None`
/// so the caller can seed the recommended defaults.
pub fn load_security_settings(
    database: &Database,
) -> Result<Option<crate::domain::security_settings::SecuritySettings>, DatabaseError> {
    let connection = database.connection()?;
    let Some(value) = read_setting(&connection, SECURITY_SETTINGS_KEY)? else {
        return Ok(None);
    };
    Ok(serde_json::from_str(&value)
        .ok()
        .map(crate::domain::security_settings::SecuritySettings::with_defaults))
}

/// Persist a validated security policy.
pub fn save_security_settings(
    database: &Database,
    settings: &crate::domain::security_settings::SecuritySettings,
) -> Result<(), DatabaseError> {
    let value =
        serde_json::to_string(settings).map_err(|error| DatabaseError::new(error.to_string()))?;
    let connection = database.connection()?;
    write_setting(&connection, SECURITY_SETTINGS_KEY, &value)
}
fn read_setting(connection: &Connection, key: &str) -> Result<Option<String>, DatabaseError> {
    connection
        .query_row("SELECT value FROM setting WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()
        .map_err(Into::into)
}
fn write_setting(connection: &Connection, key: &str, value: &str) -> Result<(), DatabaseError> {
    connection.execute(
        "INSERT INTO setting (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::theme::{ThemeMode, ThemePalette};

    #[test]
    fn encryption_settings_default_and_round_trip() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            load_encryption_idle_timeout(&database).unwrap(), // allow-unwrap: test setup.
            IdleTimeout::OneHour
        );
        for timeout in IdleTimeout::ALL {
            save_encryption_idle_timeout(&database, timeout).unwrap(); // allow-unwrap: test setup.
            assert_eq!(
                load_encryption_idle_timeout(&database).unwrap(), // allow-unwrap: test setup.
                timeout
            );
        }
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute(
                "INSERT INTO setting (key, value) VALUES ('encryption_idle_timeout', 'bogus')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [],
            )
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            load_encryption_idle_timeout(&database).unwrap(), // allow-unwrap: test setup.
            IdleTimeout::OneHour
        );
    }

    #[test]
    fn table_page_sizes_default_round_trip_and_fall_back_per_key() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        for table in TableId::ALL {
            assert_eq!(
                load_interface_settings(&database)
                    .unwrap() // allow-unwrap: test setup.
                    .table_page_sizes
                    .get(table),
                TablePageSize::Ten,
            );
        }
        for table in TableId::ALL {
            for size in TablePageSize::ALL {
                save_table_page_size(&database, table, size).unwrap(); // allow-unwrap: test setup.
                assert_eq!(
                    load_interface_settings(&database)
                        .unwrap() // allow-unwrap: test setup.
                        .table_page_sizes
                        .get(table),
                    size,
                );
                let count: i64 = database
                    .connection()
                    .unwrap() // allow-unwrap: test setup.
                    .query_row(
                        "SELECT COUNT(*) FROM setting WHERE key = ?1",
                        [table.storage_key()],
                        |row| row.get(0),
                    )
                    .unwrap(); // allow-unwrap: test setup.
                assert_eq!(count, 1);
            }
        }
        save_table_page_size(&database, TableId::Addresses, TablePageSize::FiveHundred).unwrap(); // allow-unwrap: test setup.
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute(
                "UPDATE setting SET value = '97' WHERE key = ?1",
                [TableId::Addresses.storage_key()],
            )
            .unwrap(); // allow-unwrap: test setup.
        let loaded = load_interface_settings(&database).unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            loaded.table_page_sizes.get(TableId::Addresses),
            TablePageSize::Ten,
        );
        assert_eq!(
            loaded.table_page_sizes.get(TableId::ExchangeAccounts),
            TablePageSize::FiveHundred,
        );
    }
    #[test]
    fn missing_settings_use_defaults() {
        let database = Database::open_in_memory().unwrap();
        assert_eq!(load(&database).unwrap(), ThemePreference::default());
    }
    #[test]
    fn theme_preference_round_trips() {
        let database = Database::open_in_memory().unwrap();
        let saved = ThemePreference {
            palette: ThemePalette::Sumi,
            mode: ThemeMode::Dark,
        };
        save(&database, &saved).unwrap();
        assert_eq!(load(&database).unwrap(), saved);
    }
    #[test]
    fn saving_again_updates_the_existing_rows() {
        let database = Database::open_in_memory().unwrap();
        let first = ThemePreference {
            palette: ThemePalette::Ocean,
            mode: ThemeMode::Light,
        };
        let second = ThemePreference {
            palette: ThemePalette::Orange,
            mode: ThemeMode::Dark,
        };
        save(&database, &first).unwrap();
        save(&database, &second).unwrap();
        let count: i64 = database
            .connection()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM setting", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 2);
        assert_eq!(load(&database).unwrap(), second);
    }
    #[test]
    fn default_fiat_currency_falls_back_to_usd_and_round_trips() {
        let database = Database::open_in_memory().unwrap();
        assert_eq!(load_default_fiat_currency(&database).unwrap(), "USD");
        save_default_fiat_currency(&database, "EUR").unwrap();
        assert_eq!(load_default_fiat_currency(&database).unwrap(), "EUR");
        save_default_fiat_currency(&database, "RON").unwrap();
        let count: i64 = database
            .connection()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM setting WHERE key = 'default_fiat_currency'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
        assert_eq!(load_default_fiat_currency(&database).unwrap(), "RON");
    }
    #[test]
    fn on_chain_link_scoring_round_trips_and_normalizes() {
        let database = Database::open_in_memory().unwrap();
        assert_eq!(
            load_on_chain_link_scoring(&database).unwrap(),
            OnChainLinkScoringSettings::default(),
        );
        let scoring = OnChainLinkScoringSettings {
            min_match_score: 0.85,
            amount_evidence_weight: -1.0,
            amount_tolerance_sats: 0.0,
            ..OnChainLinkScoringSettings::default()
        };
        let saved = save_on_chain_link_scoring(&database, &scoring).unwrap();
        assert_eq!(saved.min_match_score, 0.85);
        assert_eq!(saved.amount_evidence_weight, 0.0);
        assert_eq!(saved.amount_tolerance_sats, 5_000.0);
        assert_eq!(load_on_chain_link_scoring(&database).unwrap(), saved);
    }
    #[test]
    fn stored_minimum_is_normalized_and_a_missing_one_defaults() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let mut value = serde_json::to_value(OnChainLinkScoringSettings::default()).unwrap(); // allow-unwrap: test setup.
        value["min_match_score"] = serde_json::json!(2.0);
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute(
                "INSERT INTO setting (key, value) VALUES ('on_chain_link_scoring', ?1)",
                [value.to_string()],
            )
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            load_on_chain_link_scoring(&database)
                .unwrap() // allow-unwrap: test setup.
                .min_match_score,
            1.0,
        );

        let mut missing = serde_json::to_value(OnChainLinkScoringSettings::default()).unwrap(); // allow-unwrap: test setup.
        missing
            .as_object_mut()
            .unwrap() // allow-unwrap: test setup.
            .remove("min_match_score");
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute(
                "UPDATE setting SET value = ?1 WHERE key = 'on_chain_link_scoring'",
                [missing.to_string()],
            )
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            load_on_chain_link_scoring(&database)
                .unwrap() // allow-unwrap: test setup.
                .min_match_score,
            0.9,
        );
    }
    #[test]
    fn invalid_on_chain_link_scoring_falls_back_to_defaults() {
        let database = Database::open_in_memory().unwrap();
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute(
                "INSERT INTO setting (key, value) VALUES ('on_chain_link_scoring', 'not-json')",
                [],
            )
            .unwrap();
        assert_eq!(
            load_on_chain_link_scoring(&database).unwrap(),
            OnChainLinkScoringSettings::default(),
        );
    }
    #[test]
    fn interface_settings_default_to_auto_navigation_and_holdings() {
        let database = Database::open_in_memory().unwrap();
        let defaults = load_interface_settings(&database).unwrap();
        assert_eq!(defaults.navigation_position, NavigationPosition::Auto);
        assert!(!defaults.side_nav_collapsed);
        assert_eq!(defaults.addresses_chart_view, AddressesChartView::Holdings);
        assert!(defaults.confirm_destructive_actions);
    }
    #[test]
    fn navigation_position_round_trips_and_rejects_unknown_values() {
        let database = Database::open_in_memory().unwrap();
        for position in NavigationPosition::ALL {
            save_navigation_position(&database, position).unwrap();
            assert_eq!(
                load_interface_settings(&database)
                    .unwrap()
                    .navigation_position,
                position,
            );
        }
        database
            .connection()
            .unwrap()
            .execute(
                "INSERT INTO setting (key, value)
                 VALUES ('navigation_position', 'diagonal')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [],
            )
            .unwrap();
        assert_eq!(
            load_interface_settings(&database)
                .unwrap()
                .navigation_position,
            NavigationPosition::Auto,
        );
    }
    #[test]
    fn addresses_chart_view_round_trips_and_invalid_values_fall_back_to_holdings() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            load_interface_settings(&database)
                .unwrap() // allow-unwrap: test setup.
                .addresses_chart_view,
            AddressesChartView::Holdings,
        );
        for view in AddressesChartView::ALL {
            save_addresses_chart_view(&database, view).unwrap(); // allow-unwrap: test setup.
            assert_eq!(
                load_interface_settings(&database)
                    .unwrap() // allow-unwrap: test setup.
                    .addresses_chart_view,
                view,
            );
            let count: i64 = database
                .connection()
                .unwrap() // allow-unwrap: test setup.
                .query_row(
                    "SELECT COUNT(*) FROM setting WHERE key = 'addresses_chart_view'",
                    [],
                    |row| row.get(0),
                )
                .unwrap(); // allow-unwrap: test setup.
            assert_eq!(count, 1);
        }
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute(
                "INSERT INTO setting (key, value)
                 VALUES ('addresses_chart_view', 'both')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [],
            )
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(
            load_interface_settings(&database)
                .unwrap() // allow-unwrap: test setup.
                .addresses_chart_view,
            AddressesChartView::Holdings,
        );
    }
    #[test]
    fn side_nav_collapsed_round_trips_and_invalid_values_expand() {
        let database = Database::open_in_memory().unwrap();
        save_side_nav_collapsed(&database, true).unwrap();
        assert!(
            load_interface_settings(&database)
                .unwrap()
                .side_nav_collapsed
        );
        save_side_nav_collapsed(&database, false).unwrap();
        assert!(
            !load_interface_settings(&database)
                .unwrap()
                .side_nav_collapsed
        );
        database
            .connection()
            .unwrap()
            .execute(
                "INSERT INTO setting (key, value)
                 VALUES ('side_nav_collapsed', 'sideways')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [],
            )
            .unwrap();
        assert!(
            !load_interface_settings(&database)
                .unwrap()
                .side_nav_collapsed
        );
    }
    #[test]
    fn obsolete_date_range_support_rows_are_ignored_and_preserved() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .execute_batch(
                "INSERT INTO setting (key, value)
                 VALUES ('show_date_range_support', 'true'),
                        ('show_flow_date_range_helper', 'true')",
            )
            .unwrap(); // allow-unwrap: test setup.
        let settings = load_interface_settings(&database).unwrap(); // allow-unwrap: test setup.
        assert_eq!(settings.navigation_position, NavigationPosition::Auto);
        let stored: i64 = database
            .connection()
            .unwrap() // allow-unwrap: test setup.
            .query_row(
                "SELECT COUNT(*) FROM setting
                 WHERE key IN ('show_date_range_support', 'show_flow_date_range_helper')",
                [],
                |row| row.get(0),
            )
            .unwrap(); // allow-unwrap: test setup.
        assert_eq!(stored, 2);
    }
    #[test]
    fn removed_stored_values_fall_back_to_defaults() {
        for palette in [
            "orchid",
            "graphite-lime",
            "sunset",
            "ledger",
            "aurum",
            "forest",
        ] {
            let database = Database::open_in_memory().unwrap();
            database
                .connection()
                .unwrap()
                .execute(
                    "INSERT INTO setting (key, value) VALUES ('theme', ?1), ('mode', 'system')",
                    [palette],
                )
                .unwrap();
            assert_eq!(load(&database).unwrap(), ThemePreference::default());
        }
    }
    #[test]
    fn retired_theme_values_load_as_ocean_without_rewriting_storage() {
        for palette in ["aurum", "forest"] {
            let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
            database
                .connection()
                .unwrap() // allow-unwrap: test setup.
                .execute(
                    "INSERT INTO setting (key, value) VALUES ('theme', ?1), ('mode', 'light')",
                    [palette],
                )
                .unwrap(); // allow-unwrap: test setup.
            assert_eq!(
                load(&database).unwrap(), // allow-unwrap: test setup.
                ThemePreference {
                    palette: ThemePalette::Ocean,
                    mode: ThemeMode::Light,
                },
            );
            let stored: String = database
                .connection()
                .unwrap() // allow-unwrap: test setup.
                .query_row("SELECT value FROM setting WHERE key = 'theme'", [], |row| {
                    row.get(0)
                })
                .unwrap(); // allow-unwrap: test setup.
            assert_eq!(stored, palette);
        }
    }
    #[test]
    fn invalid_stored_values_fall_back_to_defaults() {
        let database = Database::open_in_memory().unwrap();
        database
            .connection()
            .unwrap()
            .execute(
                "INSERT INTO setting (key, value)
                 VALUES ('theme', 'unknown'), ('mode', 'unknown')",
                [],
            )
            .unwrap();
        assert_eq!(load(&database).unwrap(), ThemePreference::default());
    }
}
