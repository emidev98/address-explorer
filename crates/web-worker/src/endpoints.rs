//! Endpoint manifest for the browser worker.
//!
//! `rpc::dispatch` and the vault/data handlers in `worker` must agree with
//! this table. The integration test in `tests/endpoints.rs` compares the
//! source lists so a new wrapper or arm cannot land alone.

/// Every worker endpoint and whether success must await the commit barrier.
pub(crate) const ENDPOINTS: &[(&str, bool)] = &[
    ("addresses.delete", true),
    ("addresses.overview", false),
    ("addresses.save", true),
    ("addresses.update", true),
    ("addresses.validate", false),
    ("catalogs.category_delete_preview", false),
    ("catalogs.create_category", true),
    ("catalogs.create_type", true),
    ("catalogs.delete_category", true),
    ("catalogs.delete_types", true),
    ("catalogs.import", true),
    ("catalogs.import_preview", false),
    ("catalogs.list_categories", false),
    ("catalogs.list_types", false),
    ("catalogs.options", false),
    ("catalogs.rename_category", true),
    ("catalogs.types_delete_preview", false),
    ("catalogs.update_type", true),
    ("data.clear", false),
    ("data.export_encrypted", false),
    ("data.import_encrypted", false),
    ("encryption.change_password", false),
    ("encryption.lock", false),
    ("encryption.reset", false),
    ("encryption.save_idle_timeout", false),
    ("encryption.setup", false),
    ("encryption.status", false),
    ("encryption.touch", false),
    ("encryption.unlock", false),
    ("exchanges.clear_link", true),
    ("exchanges.create", true),
    ("exchanges.csv_import", true),
    ("exchanges.csv_preview", false),
    ("exchanges.delete", true),
    ("exchanges.get", false),
    ("exchanges.index_gap", true),
    ("exchanges.link", true),
    ("exchanges.link_candidates", false),
    ("exchanges.list", false),
    ("exchanges.reconcile", true),
    ("exchanges.reconcile_many", true),
    ("exchanges.transaction_get", false),
    ("exchanges.transaction_save", true),
    ("exchanges.transactions_delete", true),
    ("exchanges.transactions_list", false),
    ("exchanges.update", true),
    ("flow.filter_options", false),
    ("flow.links", false),
    ("flow.links_evidence", false),
    ("flow.overview", false),
    ("prices.conversions", false),
    ("prices.currencies", false),
    ("prices.delete", true),
    ("prices.ensure_currency_history", true),
    ("prices.latest", false),
    ("prices.list", false),
    ("prices.series", false),
    ("prices.sync", true),
    ("prices.update", true),
    ("session.status", false),
    ("settings.get_default_fiat_currency", false),
    ("settings.get_interface", false),
    ("settings.get_on_chain_link_scoring", false),
    ("settings.get_security", false),
    ("settings.get_theme", false),
    ("settings.save_addresses_chart_view", true),
    ("settings.save_confirm_destructive_actions", true),
    ("settings.save_default_fiat_currency", true),
    ("settings.save_navigation_position", true),
    ("settings.save_on_chain_link_scoring", true),
    ("settings.save_security", true),
    ("settings.save_show_date_range_support", true),
    ("settings.save_side_nav_collapsed", true),
    ("settings.save_theme", true),
    ("transactions.sync_address", true),
    ("transactions.sync_addresses", true),
];

/// Whether a successful endpoint changes data and must wait for the browser
/// commit barrier before reporting success.
pub fn is_write(endpoint: &str) -> bool {
    ENDPOINTS
        .iter()
        .find(|(candidate, _)| *candidate == endpoint)
        .is_some_and(|(_, write)| *write)
}
