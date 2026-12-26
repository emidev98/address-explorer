//! Browser wrappers for the catalog endpoints.

use crate::domain::address::StoredAddress;
use crate::domain::catalog::{
    CatalogBulkTarget, CatalogCategory, CatalogDeleteOutcome, CatalogDeletePreview, CatalogEntry,
    CatalogImportPreview, CatalogImportSummary, CatalogProvider, CatalogProviderDraft,
    CatalogProviderPage,
};
use crate::domain::table::TableQuery;
use dioxus_fullstack_core::ServerFnError;

pub async fn list_catalog_providers_api(
    kind: String,
    query: TableQuery,
) -> Result<CatalogProviderPage, ServerFnError> {
    let path = format!("/api/settings/catalogs/{kind}/providers/list");
    crate::web_post_body!(
        "catalogs.list_providers",
        &path,
        { "kind": kind, "query": query }
    )
}

// Used by the provider address subrows in the catalog settings screen.
#[allow(dead_code)]
pub async fn list_catalog_provider_addresses_api(
    kind: String,
    id: i64,
) -> Result<Vec<StoredAddress>, ServerFnError> {
    let path = format!("/api/settings/catalogs/{kind}/providers/{id}/addresses");
    crate::web_get_query!(
        "catalogs.list_provider_addresses",
        &path,
        { "kind": kind, "id": id }
    )
}

pub async fn create_catalog_provider_api(
    kind: String,
    draft: CatalogProviderDraft,
) -> Result<CatalogProvider, ServerFnError> {
    let path = format!("/api/settings/catalogs/{kind}/providers");
    crate::web_post_body!(
        "catalogs.create_provider",
        &path,
        { "kind": kind, "draft": draft }
    )
}

pub async fn update_catalog_provider_api(
    kind: String,
    id: i64,
    draft: CatalogProviderDraft,
) -> Result<CatalogProvider, ServerFnError> {
    let path = format!("/api/settings/catalogs/{kind}/providers/{id}");
    crate::web_put_body!(
        "catalogs.update_provider",
        &path,
        { "kind": kind, "id": id, "draft": draft }
    )
}

pub async fn catalog_providers_delete_preview_api(
    kind: String,
    target: CatalogBulkTarget,
) -> Result<CatalogDeletePreview, ServerFnError> {
    let path = format!("/api/settings/catalogs/{kind}/providers/delete-preview");
    crate::web_post_body!(
        "catalogs.providers_delete_preview",
        &path,
        { "kind": kind, "target": target }
    )
}

pub async fn delete_catalog_providers_api(
    kind: String,
    target: CatalogBulkTarget,
    cascade: bool,
) -> Result<CatalogDeleteOutcome, ServerFnError> {
    let path = format!("/api/settings/catalogs/{kind}/providers/delete");
    crate::web_post_body!(
        "catalogs.delete_providers",
        &path,
        { "kind": kind, "target": target, "cascade": cascade }
    )
}

pub async fn list_catalog_categories_api(
    kind: String,
) -> Result<Vec<CatalogCategory>, ServerFnError> {
    let path = format!("/api/settings/catalogs/{kind}/categories");
    crate::web_get_query!("catalogs.list_categories", &path, { "kind": kind })
}

pub async fn create_catalog_category_api(
    kind: String,
    name: String,
) -> Result<CatalogCategory, ServerFnError> {
    let path = format!("/api/settings/catalogs/{kind}/categories");
    crate::web_post_body!(
        "catalogs.create_category",
        &path,
        { "kind": kind, "name": name }
    )
}

pub async fn rename_catalog_category_api(
    kind: String,
    id: i64,
    name: String,
) -> Result<CatalogCategory, ServerFnError> {
    let path = format!("/api/settings/catalogs/{kind}/categories/{id}");
    crate::web_put_body!(
        "catalogs.rename_category",
        &path,
        { "kind": kind, "id": id, "name": name }
    )
}

pub async fn catalog_category_delete_preview_api(
    kind: String,
    id: i64,
) -> Result<CatalogDeletePreview, ServerFnError> {
    let path = format!("/api/settings/catalogs/{kind}/categories/delete-preview");
    crate::web_post_body!(
        "catalogs.category_delete_preview",
        &path,
        { "kind": kind, "id": id }
    )
}

pub async fn delete_catalog_category_api(
    kind: String,
    id: i64,
    cascade: bool,
) -> Result<CatalogDeleteOutcome, ServerFnError> {
    let path = format!("/api/settings/catalogs/{kind}/categories/delete");
    crate::web_post_body!(
        "catalogs.delete_category",
        &path,
        { "kind": kind, "id": id, "cascade": cascade }
    )
}

pub async fn catalog_import_preview_api(
    kind: String,
    csv_text: String,
) -> Result<CatalogImportPreview, ServerFnError> {
    let path = format!("/api/settings/catalogs/{kind}/import/preview");
    crate::web_post_body!(
        "catalogs.import_preview",
        &path,
        { "kind": kind, "csv_text": csv_text }
    )
}

pub async fn catalog_import_api(
    kind: String,
    csv_text: String,
) -> Result<CatalogImportSummary, ServerFnError> {
    let path = format!("/api/settings/catalogs/{kind}/import");
    crate::web_post_body!(
        "catalogs.import",
        &path,
        { "kind": kind, "csv_text": csv_text }
    )
}

pub async fn catalog_options_api(kind: String) -> Result<Vec<CatalogEntry>, ServerFnError> {
    let path = format!("/api/settings/catalogs/{kind}/options");
    crate::web_get_query!("catalogs.options", &path, { "kind": kind })
}
