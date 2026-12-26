//! Catalog endpoints: the exchange and wallet provider catalogs, their
//! categories, cascade deletion, and the create-only CSV import.
//!
//! The generic endpoints take the kind as a path segment (`exchange` or
//! `wallet`); the controller parses it before any service call.
#[cfg(feature = "server")]
use super::open_database;
#[cfg(feature = "server")]
use crate::application::catalogs::CatalogService;
use crate::domain::address::StoredAddress;
#[cfg(feature = "server")]
use crate::domain::catalog::CatalogKind;
use crate::domain::catalog::{
    CatalogBulkTarget, CatalogCategory, CatalogDeleteOutcome, CatalogDeletePreview, CatalogEntry,
    CatalogImportPreview, CatalogImportSummary, CatalogProvider, CatalogProviderDraft,
    CatalogProviderPage,
};
use crate::domain::table::TableQuery;
use dioxus::prelude::*;
#[cfg(feature = "server")]
fn parse_kind(value: &str) -> Result<CatalogKind, ServerFnError> {
    CatalogKind::parse(value)
        .ok_or_else(|| ServerFnError::new(format!("Unknown catalog kind: {value}")))
}
#[server]
#[post("/api/settings/catalogs/:kind/providers/list")]
pub async fn list_catalog_providers_api(
    kind: String,
    query: TableQuery,
) -> Result<CatalogProviderPage, ServerFnError> {
    remote_post!(
        __api_activity,
        "/api/settings/catalogs/{}/providers/list",
        [kind],
        [],
        [query]
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    CatalogService::connect(open_database()?)
        .with_progress(progress)
        .list_providers(parse_kind(&kind)?, &query)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
#[server]
#[get("/api/settings/catalogs/:kind/providers/:id/addresses")]
pub async fn list_catalog_provider_addresses_api(
    kind: String,
    id: i64,
) -> Result<Vec<StoredAddress>, ServerFnError> {
    remote_get!(
        __api_activity,
        "/api/settings/catalogs/{}/providers/{}/addresses",
        [kind, id],
        []
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    CatalogService::connect(open_database()?)
        .with_progress(progress)
        .list_provider_addresses(parse_kind(&kind)?, id)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
#[server]
#[post("/api/settings/catalogs/:kind/providers")]
pub async fn create_catalog_provider_api(
    kind: String,
    draft: CatalogProviderDraft,
) -> Result<CatalogProvider, ServerFnError> {
    remote_post!(
        __api_activity,
        "/api/settings/catalogs/{}/providers",
        [kind],
        [],
        [draft]
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    CatalogService::connect(open_database()?)
        .with_progress(progress)
        .create_provider(parse_kind(&kind)?, draft)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
#[server]
#[put("/api/settings/catalogs/:kind/providers/:id")]
pub async fn update_catalog_provider_api(
    kind: String,
    id: i64,
    draft: CatalogProviderDraft,
) -> Result<CatalogProvider, ServerFnError> {
    remote_put!(
        __api_activity,
        "/api/settings/catalogs/{}/providers/{}",
        [kind, id],
        [],
        [draft]
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    CatalogService::connect(open_database()?)
        .with_progress(progress)
        .update_provider(parse_kind(&kind)?, id, draft)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
#[server]
#[post("/api/settings/catalogs/:kind/providers/delete-preview")]
pub async fn catalog_providers_delete_preview_api(
    kind: String,
    target: CatalogBulkTarget,
) -> Result<CatalogDeletePreview, ServerFnError> {
    remote_post!(
        __api_activity,
        "/api/settings/catalogs/{}/providers/delete-preview",
        [kind],
        [],
        [target]
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    CatalogService::connect(open_database()?)
        .with_progress(progress)
        .delete_preview(parse_kind(&kind)?, &target)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
#[server]
#[post("/api/settings/catalogs/:kind/providers/delete")]
pub async fn delete_catalog_providers_api(
    kind: String,
    target: CatalogBulkTarget,
    cascade: bool,
) -> Result<CatalogDeleteOutcome, ServerFnError> {
    remote_post!(
        __api_activity,
        "/api/settings/catalogs/{}/providers/delete",
        [kind],
        [],
        [target, cascade]
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    CatalogService::connect(open_database()?)
        .with_progress(progress)
        .delete_providers(parse_kind(&kind)?, &target, cascade)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
#[server]
#[get("/api/settings/catalogs/:kind/categories")]
pub async fn list_catalog_categories_api(
    kind: String,
) -> Result<Vec<CatalogCategory>, ServerFnError> {
    remote_get!(
        __api_activity,
        "/api/settings/catalogs/{}/categories",
        [kind],
        []
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    CatalogService::connect(open_database()?)
        .with_progress(progress)
        .list_categories(parse_kind(&kind)?)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
#[server]
#[post("/api/settings/catalogs/:kind/categories")]
pub async fn create_catalog_category_api(
    kind: String,
    name: String,
) -> Result<CatalogCategory, ServerFnError> {
    remote_post!(
        __api_activity,
        "/api/settings/catalogs/{}/categories",
        [kind],
        [],
        [name]
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    CatalogService::connect(open_database()?)
        .with_progress(progress)
        .create_category(parse_kind(&kind)?, &name)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
#[server]
#[put("/api/settings/catalogs/:kind/categories/:id")]
pub async fn rename_catalog_category_api(
    kind: String,
    id: i64,
    name: String,
) -> Result<CatalogCategory, ServerFnError> {
    remote_put!(
        __api_activity,
        "/api/settings/catalogs/{}/categories/{}",
        [kind, id],
        [],
        [name]
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    CatalogService::connect(open_database()?)
        .with_progress(progress)
        .rename_category(parse_kind(&kind)?, id, &name)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
#[server]
#[post("/api/settings/catalogs/:kind/categories/delete-preview")]
pub async fn catalog_category_delete_preview_api(
    kind: String,
    id: i64,
) -> Result<CatalogDeletePreview, ServerFnError> {
    remote_post!(
        __api_activity,
        "/api/settings/catalogs/{}/categories/delete-preview",
        [kind],
        [],
        [id]
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    CatalogService::connect(open_database()?)
        .with_progress(progress)
        .delete_category_preview(parse_kind(&kind)?, id)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
#[server]
#[post("/api/settings/catalogs/:kind/categories/delete")]
pub async fn delete_catalog_category_api(
    kind: String,
    id: i64,
    cascade: bool,
) -> Result<CatalogDeleteOutcome, ServerFnError> {
    remote_post!(
        __api_activity,
        "/api/settings/catalogs/{}/categories/delete",
        [kind],
        [],
        [id, cascade]
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    CatalogService::connect(open_database()?)
        .with_progress(progress)
        .delete_category(parse_kind(&kind)?, id, cascade)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
#[server]
#[post("/api/settings/catalogs/:kind/import/preview")]
pub async fn catalog_import_preview_api(
    kind: String,
    csv_text: String,
) -> Result<CatalogImportPreview, ServerFnError> {
    remote_post!(
        __api_activity,
        "/api/settings/catalogs/{}/import/preview",
        [kind],
        [],
        [csv_text]
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    CatalogService::connect(open_database()?)
        .with_progress(progress)
        .preview_import(parse_kind(&kind)?, &csv_text)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
#[server]
#[post("/api/settings/catalogs/:kind/import")]
pub async fn catalog_import_api(
    kind: String,
    csv_text: String,
) -> Result<CatalogImportSummary, ServerFnError> {
    remote_post!(
        __api_activity,
        "/api/settings/catalogs/{}/import",
        [kind],
        [],
        [csv_text]
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    CatalogService::connect(open_database()?)
        .with_progress(progress)
        .import_csv(parse_kind(&kind)?, &csv_text)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
/// Every provider option of one kind for the pickers across the app.
#[server]
#[get("/api/settings/catalogs/:kind/options")]
pub async fn catalog_options_api(kind: String) -> Result<Vec<CatalogEntry>, ServerFnError> {
    remote_get!(
        __api_activity,
        "/api/settings/catalogs/{}/options",
        [kind],
        []
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    CatalogService::connect(open_database()?)
        .with_progress(progress)
        .options(parse_kind(&kind)?)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
