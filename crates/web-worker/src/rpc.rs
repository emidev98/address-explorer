//! Endpoint dispatcher executed inside the SharedWorker.
//!
//! The dispatcher mirrors the native `#[server]` controller bodies. It is a
//! transport adapter: argument decoding, one application-service call, and
//! JSON encoding. Business rules and SQL stay in the application/data layers.

use crate::application;
use crate::db::BrowserDatabase;
use crate::domain;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

fn arg<T: DeserializeOwned>(payload: &Value, name: &str) -> Result<T, String> {
    serde_json::from_value(payload.get(name).cloned().unwrap_or(Value::Null))
        .map_err(|error| format!("invalid `{name}` argument: {error}"))
}

fn encode<T: Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| format!("could not encode the response: {error}"))
}

fn parse_kind(value: &str) -> Result<domain::catalog::CatalogKind, String> {
    domain::catalog::CatalogKind::parse(value)
        .ok_or_else(|| format!("unknown catalog kind: {value}"))
}

pub use crate::endpoints::is_write;

/// Execute one endpoint against the browser database.
pub async fn dispatch(
    db: &mut BrowserDatabase,
    endpoint: &str,
    payload: Value,
    _progress: application::ProgressReporter,
) -> Result<Value, String> {
    let database = &db.database;
    match endpoint {
        // ---- addresses ----
        "addresses.cost_basis" => {
            let query: domain::cost_basis::AddressCostBasisQuery = arg(&payload, "query")?;
            encode(
                application::cost_basis::AddressCostBasisService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .cost_basis(&query)
                    .await
                    .map_err(|error| error.to_string())?,
            )
        }
        "addresses.overview" => {
            let query = arg(&payload, "query")?;
            encode(
                application::addresses::AddressService::connect(database.clone())
                    .addresses_overview(&query)
                    .map_err(|error| error.to_string())?,
            )
        }
        "addresses.validate" => {
            let address: String = arg(&payload, "address")?;
            encode(
                application::addresses::validate_address(&address)
                    .map_err(|error| error.to_string())?,
            )
        }
        "addresses.save" => {
            let address: String = arg(&payload, "address")?;
            let description: Option<String> = arg(&payload, "description")?;
            let exchange_id: Option<i64> = arg(&payload, "exchange_id")?;
            let wallet_id: Option<i64> = arg(&payload, "wallet_id")?;
            let indexing: domain::address::AddressIndexingMode = arg(&payload, "indexing")?;
            let result = application::addresses::AddressService::connect(database.clone())
                .import_address_with_indexing(
                    &address,
                    description.as_deref(),
                    exchange_id,
                    wallet_id,
                    indexing,
                )
                .await;
            match result {
                Ok(imported) => encode(domain::address::AddressSaveOutcome::Imported(Box::new(
                    imported,
                ))),
                Err(application::addresses::AddressServiceError::AlreadyExists) => {
                    encode(domain::address::AddressSaveOutcome::Duplicate)
                }
                Err(error) => Err(error.to_string()),
            }
        }
        "addresses.update" => {
            let address: String = arg(&payload, "address")?;
            let description: Option<String> = arg(&payload, "description")?;
            let exchange_id: Option<i64> = arg(&payload, "exchange_id")?;
            let wallet_id: Option<i64> = arg(&payload, "wallet_id")?;
            encode(
                application::addresses::AddressService::connect(database.clone())
                    .update_address(&address, description.as_deref(), exchange_id, wallet_id)
                    .map_err(|error| error.to_string())?,
            )
        }
        "addresses.delete" => {
            let target: domain::address::AddressBulkTarget = arg(&payload, "target")?;
            encode(
                application::addresses::AddressService::connect(database.clone())
                    .delete_addresses(&target)
                    .map_err(|error| error.to_string())?,
            )
        }

        // ---- catalogs ----
        "catalogs.list_provider_addresses" => {
            let kind: String = arg(&payload, "kind")?;
            let id: i64 = arg(&payload, "id")?;
            encode(
                application::catalogs::CatalogService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .list_provider_addresses(parse_kind(&kind)?, id)
                    .map_err(|error| error.to_string())?,
            )
        }
        "catalogs.list_providers" => {
            let kind: String = arg(&payload, "kind")?;
            let query: domain::table::TableQuery = arg(&payload, "query")?;
            encode(
                application::catalogs::CatalogService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .list_providers(parse_kind(&kind)?, &query)
                    .map_err(|error| error.to_string())?,
            )
        }
        "catalogs.create_provider" => {
            let kind: String = arg(&payload, "kind")?;
            let draft: domain::catalog::CatalogProviderDraft = arg(&payload, "draft")?;
            encode(
                application::catalogs::CatalogService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .create_provider(parse_kind(&kind)?, draft)
                    .map_err(|error| error.to_string())?,
            )
        }
        "catalogs.update_provider" => {
            let kind: String = arg(&payload, "kind")?;
            let id: i64 = arg(&payload, "id")?;
            let draft: domain::catalog::CatalogProviderDraft = arg(&payload, "draft")?;
            encode(
                application::catalogs::CatalogService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .update_provider(parse_kind(&kind)?, id, draft)
                    .map_err(|error| error.to_string())?,
            )
        }
        "catalogs.providers_delete_preview" => {
            let kind: String = arg(&payload, "kind")?;
            let target: domain::catalog::CatalogBulkTarget = arg(&payload, "target")?;
            encode(
                application::catalogs::CatalogService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .delete_preview(parse_kind(&kind)?, &target)
                    .map_err(|error| error.to_string())?,
            )
        }
        "catalogs.delete_providers" => {
            let kind: String = arg(&payload, "kind")?;
            let target: domain::catalog::CatalogBulkTarget = arg(&payload, "target")?;
            let cascade: bool = arg(&payload, "cascade")?;
            encode(
                application::catalogs::CatalogService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .delete_providers(parse_kind(&kind)?, &target, cascade)
                    .map_err(|error| error.to_string())?,
            )
        }
        "catalogs.list_categories" => {
            let kind: String = arg(&payload, "kind")?;
            encode(
                application::catalogs::CatalogService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .list_categories(parse_kind(&kind)?)
                    .map_err(|error| error.to_string())?,
            )
        }
        "catalogs.create_category" => {
            let kind: String = arg(&payload, "kind")?;
            let name: String = arg(&payload, "name")?;
            encode(
                application::catalogs::CatalogService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .create_category(parse_kind(&kind)?, &name)
                    .map_err(|error| error.to_string())?,
            )
        }
        "catalogs.rename_category" => {
            let kind: String = arg(&payload, "kind")?;
            let id: i64 = arg(&payload, "id")?;
            let name: String = arg(&payload, "name")?;
            encode(
                application::catalogs::CatalogService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .rename_category(parse_kind(&kind)?, id, &name)
                    .map_err(|error| error.to_string())?,
            )
        }
        "catalogs.category_delete_preview" => {
            let kind: String = arg(&payload, "kind")?;
            let id: i64 = arg(&payload, "id")?;
            encode(
                application::catalogs::CatalogService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .delete_category_preview(parse_kind(&kind)?, id)
                    .map_err(|error| error.to_string())?,
            )
        }
        "catalogs.delete_category" => {
            let kind: String = arg(&payload, "kind")?;
            let id: i64 = arg(&payload, "id")?;
            let cascade: bool = arg(&payload, "cascade")?;
            encode(
                application::catalogs::CatalogService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .delete_category(parse_kind(&kind)?, id, cascade)
                    .map_err(|error| error.to_string())?,
            )
        }
        "catalogs.import_preview" => {
            let kind: String = arg(&payload, "kind")?;
            let csv_text: String = arg(&payload, "csv_text")?;
            encode(
                application::catalogs::CatalogService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .preview_import(parse_kind(&kind)?, &csv_text)
                    .map_err(|error| error.to_string())?,
            )
        }
        "catalogs.import" => {
            let kind: String = arg(&payload, "kind")?;
            let csv_text: String = arg(&payload, "csv_text")?;
            encode(
                application::catalogs::CatalogService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .import_csv(parse_kind(&kind)?, &csv_text)
                    .map_err(|error| error.to_string())?,
            )
        }
        "catalogs.options" => {
            let kind: String = arg(&payload, "kind")?;
            encode(
                application::catalogs::CatalogService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .options(parse_kind(&kind)?)
                    .map_err(|error| error.to_string())?,
            )
        }

        // ---- exchanges ----
        "exchanges.list" => {
            let query = arg(&payload, "query")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .list_accounts(&query)
                    .await
                    .map_err(|error| error.to_string())?,
            )
        }
        "exchanges.get" => {
            let id: i64 = arg(&payload, "id")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .detail(id)
                    .await
                    .map_err(|error| error.to_string())?,
            )
        }
        "exchanges.create" => {
            let name: String = arg(&payload, "name")?;
            let provider_id: Option<i64> = arg(&payload, "provider_id")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .create_account(&name, provider_id)
                    .map_err(|error| error.to_string())?,
            )
        }
        "exchanges.update" => {
            let id: i64 = arg(&payload, "id")?;
            let name: String = arg(&payload, "name")?;
            let provider_id: Option<i64> = arg(&payload, "provider_id")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .update_account(id, &name, provider_id)
                    .map_err(|error| error.to_string())?,
            )
        }
        "exchanges.delete" => {
            let target: domain::exchange::ExchangeAccountBulkTarget = arg(&payload, "target")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .delete_accounts(&target)
                    .map_err(|error| error.to_string())?,
            )
        }
        "exchanges.csv_preview" => {
            let csv_text: String = arg(&payload, "csv_text")?;
            let mapping: Option<domain::exchange::ImportDataMapping> = arg(&payload, "mapping")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .preview_import_data(&csv_text, mapping.as_ref())
                    .await
                    .map_err(|error| error.to_string())?,
            )
        }
        "exchanges.csv_import" => {
            let exchange_id: Option<i64> = arg(&payload, "exchange_id")?;
            let name: Option<String> = arg(&payload, "name")?;
            let provider_id: Option<i64> = arg(&payload, "provider_id")?;
            let csv_text: String = arg(&payload, "csv_text")?;
            let mapping: Option<domain::exchange::ImportDataMapping> = arg(&payload, "mapping")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .import_data(
                        exchange_id,
                        name.as_deref(),
                        provider_id,
                        &csv_text,
                        mapping.as_ref(),
                    )
                    .await
                    .map_err(|error| error.to_string())?,
            )
        }
        "exchanges.transactions_list" => {
            let query = arg(&payload, "query")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .list_transactions(&query)
                    .await
                    .map_err(|error| error.to_string())?,
            )
        }
        "exchanges.transaction_get" => {
            let account_id: i64 = arg(&payload, "account_id")?;
            let transaction_id: i64 = arg(&payload, "transaction_id")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .get_transaction(account_id, transaction_id)
                    .await
                    .map_err(|error| error.to_string())?,
            )
        }
        "exchanges.transaction_save" => {
            let request: domain::exchange::ExchangeTransactionSaveRequest =
                arg(&payload, "request")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .save_transaction(&request)
                    .await
                    .map_err(|error| error.to_string())?,
            )
        }
        "exchanges.transactions_delete" => {
            let account_id: i64 = arg(&payload, "account_id")?;
            let target: domain::exchange::ExchangeTransactionBulkTarget = arg(&payload, "target")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .delete_transactions(account_id, &target)
                    .map_err(|error| error.to_string())?,
            )
        }
        "exchanges.reconcile" => {
            let account_id: i64 = arg(&payload, "account_id")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .reconcile(account_id)
                    .await
                    .map_err(|error| error.to_string())?,
            )
        }
        "exchanges.reconcile_many" => {
            let target: domain::exchange::ExchangeAccountBulkTarget = arg(&payload, "target")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .reconcile_many(&target)
                    .map_err(|error| error.to_string())?,
            )
        }
        "exchanges.link_candidates" => {
            let transaction_id: i64 = arg(&payload, "transaction_id")?;
            let search: String = arg(&payload, "search")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .candidates(transaction_id, &search)
                    .map_err(|error| error.to_string())?,
            )
        }
        "exchanges.link" => {
            let transaction_id: i64 = arg(&payload, "transaction_id")?;
            let txid: String = arg(&payload, "txid")?;
            let allow_duplicate: bool = arg(&payload, "allow_duplicate")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .link(transaction_id, &txid, allow_duplicate)
                    .map_err(|error| error.to_string())?,
            )
        }
        "exchanges.clear_link" => {
            let transaction_id: i64 = arg(&payload, "transaction_id")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .clear_link(transaction_id)
                    .map_err(|error| error.to_string())?,
            )
        }
        "exchanges.index_gap" => {
            let transaction_id: i64 = arg(&payload, "transaction_id")?;
            encode(
                application::exchanges::ExchangeService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .index_link_gap(transaction_id)
                    .await
                    .map_err(|error| error.to_string())?,
            )
        }

        // ---- flow ----
        "flow.filter_options" => encode(
            application::flow::FlowService::connect(database.clone())
                .filter_options()
                .map_err(|error| error.to_string())?,
        ),
        "flow.overview" => {
            let query = arg(&payload, "query")?;
            encode(
                application::flow::FlowService::connect(database.clone())
                    .overview(&query)
                    .map_err(|error| error.to_string())?,
            )
        }
        "flow.links" => {
            let query = arg(&payload, "query")?;
            encode(
                application::flow::FlowService::connect(database.clone())
                    .link_table(&query)
                    .map_err(|error| error.to_string())?,
            )
        }
        "flow.links_evidence" => {
            let query = arg(&payload, "query")?;
            encode(
                application::flow::FlowService::connect(database.clone())
                    .evidence(&query)
                    .map_err(|error| error.to_string())?,
            )
        }

        // ---- session ----
        "session.status" => encode(()),

        // ---- prices ----
        "prices.latest" => {
            let symbol: String = arg(&payload, "symbol")?;
            encode(
                application::prices::PriceService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .latest_price(&symbol)
                    .await
                    .map_err(|error| error.to_string())?,
            )
        }
        "prices.list" => {
            let query: domain::price::PriceTableQuery = arg(&payload, "query")?;
            encode(
                application::prices::list_price_page(
                    database,
                    &query.symbol,
                    query.from_time,
                    query.to_time,
                    &query.table,
                )
                .map_err(|error| error.to_string())?,
            )
        }
        "prices.sync" => {
            let symbol: String = arg(&payload, "symbol")?;
            let from_time: i64 = arg(&payload, "from_time")?;
            let to_time: i64 = arg(&payload, "to_time")?;
            let granularity: domain::price::SyncGranularity = arg(&payload, "granularity")?;
            encode(
                application::prices::PriceService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .sync_prices(&symbol, from_time, to_time, granularity)
                    .await
                    .map_err(|error| error.to_string())?,
            )
        }
        "prices.ensure_currency_history" => {
            let symbol: String = arg(&payload, "symbol")?;
            encode(
                application::prices::PriceService::connect(database.clone())
                    .with_progress(_progress.clone())
                    .ensure_currency_history(&symbol)
                    .await
                    .map_err(|error| error.to_string())?,
            )
        }
        "prices.conversions" => {
            let symbol: String = arg(&payload, "symbol")?;
            let close_time: i64 = arg(&payload, "close_time")?;
            encode(
                application::prices::list_price_conversions(database, &symbol, close_time)
                    .map_err(|error| error.to_string())?,
            )
        }
        "prices.update" => {
            let symbol: String = arg(&payload, "symbol")?;
            let close_time: i64 = arg(&payload, "close_time")?;
            let close: f64 = arg(&payload, "close")?;
            encode(
                application::prices::update_stored_price(database, &symbol, close_time, close)
                    .map_err(|error| error.to_string())?,
            )
        }
        "prices.delete" => {
            let target: domain::price::PriceBulkTarget = arg(&payload, "target")?;
            encode(
                application::prices::delete_stored_prices(database, &target)
                    .map_err(|error| error.to_string())?,
            )
        }
        "prices.series" => {
            let symbol: String = arg(&payload, "symbol")?;
            let from_time: i64 = arg(&payload, "from_time")?;
            let to_time: i64 = arg(&payload, "to_time")?;
            encode(
                application::prices::price_series(database, &symbol, from_time, to_time)
                    .map_err(|error| error.to_string())?,
            )
        }
        "prices.currencies" => encode(
            application::prices::PriceService::connect(database.clone())
                .conversion_currencies()
                .await
                .map_err(|error| error.to_string())?,
        ),

        // ---- settings ----
        "settings.get_theme" => {
            encode(application::settings::load_theme(database).map_err(|error| error.to_string())?)
        }
        "settings.save_theme" => {
            let preference: domain::theme::ThemePreference = arg(&payload, "preference")?;
            encode(
                application::settings::save_theme(database, &preference)
                    .map_err(|error| error.to_string())?,
            )
        }
        "settings.get_default_fiat_currency" => encode(
            application::settings::load_default_fiat_currency(database)
                .map_err(|error| error.to_string())?,
        ),
        "settings.save_default_fiat_currency" => {
            let symbol: String = arg(&payload, "symbol")?;
            encode(
                application::settings::save_default_fiat_currency(database, &symbol)
                    .map_err(|error| error.to_string())?,
            )
        }
        "settings.get_on_chain_link_scoring" => encode(
            application::settings::load_on_chain_link_scoring(database)
                .map_err(|error| error.to_string())?,
        ),
        "settings.save_confirm_destructive_actions" => {
            let enabled: bool = arg(&payload, "enabled")?;
            encode(
                application::settings::save_confirm_destructive_actions(database, enabled)
                    .map_err(|error| error.to_string())?,
            )
        }
        "settings.save_on_chain_link_scoring" => {
            let settings: domain::exchange::OnChainLinkScoringSettings = arg(&payload, "settings")?;
            encode(
                application::settings::save_on_chain_link_scoring(database, &settings)
                    .map_err(|error| error.to_string())?,
            )
        }
        "settings.get_interface" => encode(
            application::settings::load_interface_settings(database)
                .map_err(|error| error.to_string())?,
        ),
        "settings.save_navigation_position" => {
            let position: domain::interface_settings::NavigationPosition =
                arg(&payload, "position")?;
            encode(
                application::settings::save_navigation_position(database, position)
                    .map_err(|error| error.to_string())?,
            )
        }
        "settings.save_side_nav_collapsed" => {
            let collapsed: bool = arg(&payload, "collapsed")?;
            encode(
                application::settings::save_side_nav_collapsed(database, collapsed)
                    .map_err(|error| error.to_string())?,
            )
        }
        "settings.save_addresses_chart_view" => {
            let view: domain::interface_settings::AddressesChartView = arg(&payload, "view")?;
            encode(
                application::settings::save_addresses_chart_view(database, view)
                    .map_err(|error| error.to_string())?,
            )
        }
        "settings.save_table_page_size" => {
            let table: domain::table::TableId = arg(&payload, "table")?;
            let page_size: domain::table::TablePageSize = arg(&payload, "page_size")?;
            encode(
                application::settings::save_table_page_size(database, table, page_size)
                    .map_err(|error| error.to_string())?,
            )
        }
        "settings.get_security" => encode(
            application::settings::load_security_settings(database)
                .map_err(|error| error.to_string())?,
        ),
        "settings.save_security" => {
            let settings: domain::security_settings::SecuritySettings =
                arg(&payload, "settings_value")?;
            encode(
                application::settings::save_security_settings(database, &settings)
                    .map_err(|error| error.to_string())?,
            )
        }

        // ---- transactions ----
        "transactions.sync_address" => {
            let address: String = arg(&payload, "address")?;
            encode(
                application::transactions::TransactionService::connect(database.clone())
                    .sync_address_transactions(&address)
                    .await
                    .map_err(|error| error.to_string())?,
            )
        }
        "transactions.sync_addresses" => {
            let target: domain::address::AddressBulkTarget = arg(&payload, "target")?;
            encode(
                application::transactions::TransactionService::connect(database.clone())
                    .sync_addresses_transactions(&target)
                    .await
                    .map_err(|error| error.to_string())?,
            )
        }

        // ---- data management ----
        other => Err(format!("unknown worker endpoint: {other}")),
    }
}
