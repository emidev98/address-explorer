//! Catalog service: CRUD, the category taxonomy, cascade deletion, and the
//! create-only CSV import for the exchange and wallet provider catalogs.
use crate::application::ProgressReporter;
use crate::data::repositories::addresses as address_repository;
use crate::data::repositories::catalogs as catalog_repository;
use crate::data::repositories::catalogs::{CatalogListParams, CatalogProviderSortColumn};
use crate::data::{Database, DatabaseError};
use crate::domain::address::StoredAddress;
use crate::domain::catalog::csv as catalog_csv;
use crate::domain::catalog::{
    CatalogBulkTarget, CatalogCategory, CatalogDeleteOutcome, CatalogDeletePreview, CatalogEntry,
    CatalogImportPreview, CatalogImportSummary, CatalogKind, CatalogProvider, CatalogProviderDraft,
    CatalogProviderPage, NormalizedCatalogProviderDraft, MAX_NAME_LENGTH,
};
use crate::domain::table::{SortDirection, TableQuery};
use std::collections::HashSet;
/// Largest page a listing may request.
const MAX_PAGE_SIZE: u32 = 500;
/// Failures of the catalog service.
#[derive(Debug, thiserror::Error)]
pub enum CatalogServiceError {
    #[error("{0}")]
    Validation(String),
    #[error("{0}")]
    NotFound(String),
    #[error("A {kind} named \"{name}\" already exists.")]
    DuplicateName { kind: &'static str, name: String },
    #[error("The slug \"{slug}\" is already used by another {kind}.")]
    DuplicateSlug { kind: &'static str, slug: String },
    #[error("catalog access failed: {0}")]
    Database(#[from] DatabaseError),
}
/// Use cases of the provider catalogs of both kinds.
pub struct CatalogService {
    database: Database,
    progress: ProgressReporter,
}
impl CatalogService {
    pub fn connect(database: Database) -> Self {
        Self {
            database,
            progress: ProgressReporter::none(),
        }
    }
    pub(crate) fn with_progress(mut self, progress: ProgressReporter) -> Self {
        self.progress = progress;
        self
    }
    /// One page of providers plus the global KPI totals.
    pub fn list_providers(
        &self,
        kind: CatalogKind,
        query: &TableQuery,
    ) -> Result<CatalogProviderPage, CatalogServiceError> {
        let sort = parse_sort(query.sort_by.as_deref(), query.sort_dir, kind)?;
        let page_size = query.page_size.clamp(1, MAX_PAGE_SIZE);
        let offset = u64::from(query.page) * u64::from(page_size);
        let page = catalog_repository::list_providers(
            &self.database,
            kind,
            &CatalogListParams {
                sort,
                limit: page_size,
                offset,
            },
        )?;
        let totals = catalog_repository::totals(&self.database, kind)?;
        Ok(CatalogProviderPage { page, totals })
    }
    pub fn get_provider(
        &self,
        kind: CatalogKind,
        id: i64,
    ) -> Result<CatalogProvider, CatalogServiceError> {
        catalog_repository::get_provider(&self.database, kind, id)?.ok_or_else(|| {
            CatalogServiceError::NotFound(format!("The {} was not found.", kind.singular_label()))
        })
    }
    pub fn list_provider_addresses(
        &self,
        kind: CatalogKind,
        id: i64,
    ) -> Result<Vec<StoredAddress>, CatalogServiceError> {
        self.get_provider(kind, id)?;
        Ok(address_repository::list_provider_addresses(
            &self.database,
            kind,
            id,
        )?)
    }
    pub fn create_provider(
        &self,
        kind: CatalogKind,
        draft: CatalogProviderDraft,
    ) -> Result<CatalogProvider, CatalogServiceError> {
        let draft = normalize_draft(kind, draft)?;
        self.ensure_name_available(kind, &draft.name, None)?;
        self.ensure_slug_available(kind, &draft.slug, None)?;
        self.ensure_category(kind, draft.category_id)?;
        let id = catalog_repository::insert_provider(&self.database, kind, &draft)?;
        self.get_provider(kind, id)
    }
    pub fn update_provider(
        &self,
        kind: CatalogKind,
        id: i64,
        mut draft: CatalogProviderDraft,
    ) -> Result<CatalogProvider, CatalogServiceError> {
        let existing = self.get_provider(kind, id)?;
        if draft
            .slug
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .is_none()
        {
            draft.slug = Some(existing.slug.clone());
        }
        let draft = normalize_draft(kind, draft)?;
        if draft.slug != existing.slug {
            return Err(CatalogServiceError::Validation(
                "The slug cannot change after the provider is created.".to_string(),
            ));
        }
        self.ensure_name_available(kind, &draft.name, Some(id))?;
        self.ensure_category(kind, draft.category_id)?;
        if !catalog_repository::update_provider(&self.database, kind, id, &draft)? {
            return Err(CatalogServiceError::NotFound(format!(
                "The {} was not found.",
                kind.singular_label()
            )));
        }
        self.get_provider(kind, id)
    }
    /// Impact of deleting the given providers.
    pub fn delete_preview(
        &self,
        kind: CatalogKind,
        target: &CatalogBulkTarget,
    ) -> Result<CatalogDeletePreview, CatalogServiceError> {
        let ids = resolve_ids(&self.database, kind, target)?;
        let preview = catalog_repository::delete_preview(&self.database, kind, &ids)?;
        if preview.provider_count == 0 {
            return Err(CatalogServiceError::NotFound(format!(
                "No {} was found to delete.",
                kind.plural_label()
            )));
        }
        Ok(preview)
    }
    /// Delete providers. Without `cascade`, rows with related addresses,
    /// transactions, or exchange accounts ask for confirmation first.
    pub fn delete_providers(
        &self,
        kind: CatalogKind,
        target: &CatalogBulkTarget,
        cascade: bool,
    ) -> Result<CatalogDeleteOutcome, CatalogServiceError> {
        let ids = resolve_ids(&self.database, kind, target)?;
        let preview = catalog_repository::delete_preview(&self.database, kind, &ids)?;
        if preview.provider_count == 0 {
            return Err(CatalogServiceError::NotFound(format!(
                "No {} was found to delete.",
                kind.plural_label()
            )));
        }
        if preview.has_related_rows() && !cascade {
            return Ok(CatalogDeleteOutcome::ConfirmationRequired(Box::new(
                preview,
            )));
        }
        let summary = catalog_repository::delete_providers(&self.database, kind, &ids)?;
        Ok(CatalogDeleteOutcome::Deleted(summary))
    }
    pub fn list_categories(
        &self,
        kind: CatalogKind,
    ) -> Result<Vec<CatalogCategory>, CatalogServiceError> {
        Ok(catalog_repository::list_categories(&self.database, kind)?)
    }
    pub fn create_category(
        &self,
        kind: CatalogKind,
        name: &str,
    ) -> Result<CatalogCategory, CatalogServiceError> {
        let name = normalize_category_name(name)?;
        if catalog_repository::find_category_by_name(&self.database, kind, &name, None)?.is_some() {
            return Err(CatalogServiceError::Validation(format!(
                "A category named \"{name}\" already exists."
            )));
        }
        let id = catalog_repository::insert_category(&self.database, kind, &name)?;
        self.get_category(kind, id)
    }
    pub fn rename_category(
        &self,
        kind: CatalogKind,
        id: i64,
        name: &str,
    ) -> Result<CatalogCategory, CatalogServiceError> {
        let name = normalize_category_name(name)?;
        self.get_category(kind, id)?;
        if catalog_repository::find_category_by_name(&self.database, kind, &name, Some(id))?
            .is_some()
        {
            return Err(CatalogServiceError::Validation(format!(
                "A category named \"{name}\" already exists."
            )));
        }
        if !catalog_repository::rename_category(&self.database, kind, id, &name)? {
            return Err(CatalogServiceError::NotFound(
                "The category was not found.".to_string(),
            ));
        }
        self.get_category(kind, id)
    }
    /// Impact of deleting one category, including its providers and their
    /// related data.
    pub fn delete_category_preview(
        &self,
        kind: CatalogKind,
        id: i64,
    ) -> Result<CatalogDeletePreview, CatalogServiceError> {
        let preview = catalog_repository::delete_category_preview(&self.database, kind, id)?;
        if preview.category_count == 0 {
            return Err(CatalogServiceError::NotFound(
                "The category was not found.".to_string(),
            ));
        }
        Ok(preview)
    }
    /// Delete a category. If it still has providers, the deletion cascades
    /// through them and requires `cascade = true`.
    pub fn delete_category(
        &self,
        kind: CatalogKind,
        id: i64,
        cascade: bool,
    ) -> Result<CatalogDeleteOutcome, CatalogServiceError> {
        let preview = self.delete_category_preview(kind, id)?;
        if preview.provider_count > 0 && !cascade {
            return Ok(CatalogDeleteOutcome::ConfirmationRequired(Box::new(
                preview,
            )));
        }
        let summary = catalog_repository::delete_category(&self.database, kind, id)?;
        Ok(CatalogDeleteOutcome::Deleted(summary))
    }
    /// Every provider of one kind for the pickers across the app.
    pub fn options(&self, kind: CatalogKind) -> Result<Vec<CatalogEntry>, CatalogServiceError> {
        Ok(catalog_repository::list_options(&self.database, kind)?)
    }
    pub fn preview_import(
        &self,
        kind: CatalogKind,
        csv_text: &str,
    ) -> Result<CatalogImportPreview, CatalogServiceError> {
        Ok(self.plan_import(kind, csv_text)?.preview)
    }
    /// Create every valid row of a CSV file. Duplicate and invalid rows are
    /// skipped and reported in the summary.
    pub fn import_csv(
        &self,
        kind: CatalogKind,
        csv_text: &str,
    ) -> Result<CatalogImportSummary, CatalogServiceError> {
        let plan = self.plan_import(kind, csv_text)?;
        if let Some(error) = &plan.preview.fatal_error {
            return Err(CatalogServiceError::Validation(error.clone()));
        }
        let total_rows = plan.preview.total_rows as u64;
        let created =
            catalog_repository::insert_imported_providers(&self.database, kind, &plan.drafts)?;
        if total_rows > 0 {
            self.progress.determinate(total_rows, total_rows);
        }
        Ok(CatalogImportSummary {
            created,
            skipped_duplicates: plan.preview.duplicate_rows,
            invalid_rows: plan.preview.invalid_rows,
            uncategorized_rows: plan.preview.uncategorized_rows,
        })
    }
    fn plan_import(
        &self,
        kind: CatalogKind,
        csv_text: &str,
    ) -> Result<catalog_csv::CatalogImportPlan, CatalogServiceError> {
        self.progress.indeterminate();
        let identities = catalog_repository::list_identities(&self.database, kind)?;
        let mut existing_names = HashSet::new();
        let mut existing_slugs = HashSet::new();
        for (name, slug) in identities {
            existing_names.insert(name.to_lowercase());
            existing_slugs.insert(slug);
        }
        let categories = catalog_repository::list_categories(&self.database, kind)?;
        Ok(catalog_csv::plan_import_with_progress(
            kind,
            csv_text,
            &existing_names,
            &existing_slugs,
            &categories,
            |processed, total| {
                if total > 0 {
                    self.progress.determinate(processed, total);
                }
            },
        ))
    }
    fn get_category(
        &self,
        kind: CatalogKind,
        id: i64,
    ) -> Result<CatalogCategory, CatalogServiceError> {
        catalog_repository::get_category(&self.database, kind, id)?
            .ok_or_else(|| CatalogServiceError::NotFound("The category was not found.".to_string()))
    }
    fn ensure_name_available(
        &self,
        kind: CatalogKind,
        name: &str,
        exclude_id: Option<i64>,
    ) -> Result<(), CatalogServiceError> {
        if catalog_repository::find_by_name(&self.database, kind, name, exclude_id)?.is_some() {
            return Err(CatalogServiceError::DuplicateName {
                kind: kind.singular_label(),
                name: name.to_string(),
            });
        }
        Ok(())
    }
    fn ensure_slug_available(
        &self,
        kind: CatalogKind,
        slug: &str,
        exclude_id: Option<i64>,
    ) -> Result<(), CatalogServiceError> {
        if catalog_repository::find_by_slug(&self.database, kind, slug, exclude_id)?.is_some() {
            return Err(CatalogServiceError::DuplicateSlug {
                kind: kind.singular_label(),
                slug: slug.to_string(),
            });
        }
        Ok(())
    }
    fn ensure_category(
        &self,
        kind: CatalogKind,
        category_id: Option<i64>,
    ) -> Result<(), CatalogServiceError> {
        if let Some(category_id) = category_id {
            if catalog_repository::get_category(&self.database, kind, category_id)?.is_none() {
                return Err(CatalogServiceError::Validation(
                    "Choose an existing category for this kind.".to_string(),
                ));
            }
        }
        Ok(())
    }
}
fn normalize_draft(
    kind: CatalogKind,
    draft: CatalogProviderDraft,
) -> Result<NormalizedCatalogProviderDraft, CatalogServiceError> {
    draft.normalize(kind).map_err(|error| {
        CatalogServiceError::Validation(format!("{}: {}", error.field.label(), error.message))
    })
}
fn resolve_ids(
    database: &Database,
    kind: CatalogKind,
    target: &CatalogBulkTarget,
) -> Result<Vec<i64>, CatalogServiceError> {
    match target {
        CatalogBulkTarget::Selection { ids } => normalize_ids(ids),
        CatalogBulkTarget::All => Ok(catalog_repository::list_provider_ids(database, kind)?),
    }
}
/// Deduplicate and validate a delete id list.
fn normalize_ids(ids: &[i64]) -> Result<Vec<i64>, CatalogServiceError> {
    let mut unique = ids.to_vec();
    unique.sort_unstable();
    unique.dedup();
    if unique.is_empty() {
        return Err(CatalogServiceError::Validation(
            "Select at least one provider.".to_string(),
        ));
    }
    Ok(unique)
}
fn normalize_category_name(name: &str) -> Result<String, CatalogServiceError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CatalogServiceError::Validation(
            "Enter a category name.".to_string(),
        ));
    }
    if name.chars().count() > MAX_NAME_LENGTH {
        return Err(CatalogServiceError::Validation(format!(
            "The category name is limited to {MAX_NAME_LENGTH} characters."
        )));
    }
    Ok(name.to_string())
}
fn parse_sort(
    key: Option<&str>,
    direction: SortDirection,
    kind: CatalogKind,
) -> Result<Option<(CatalogProviderSortColumn, SortDirection)>, CatalogServiceError> {
    let Some(key) = key else {
        return Ok(None);
    };
    let column = CatalogProviderSortColumn::from_key(key)
        .ok_or_else(|| CatalogServiceError::Validation(format!("Unknown sort column: {key}")))?;
    if kind == CatalogKind::Exchange && column == CatalogProviderSortColumn::Platform {
        return Err(CatalogServiceError::Validation(
            "Platform applies only to wallet providers.".to_string(),
        ));
    }
    Ok(Some((column, direction)))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::repositories::addresses as address_repository;
    use crate::domain::address::StoredAddress;
    use crate::domain::catalog::{CustodyModel, WalletPlatform};
    use crate::domain::table::TableQuery;
    fn query() -> TableQuery {
        TableQuery {
            page_size: 25,
            ..TableQuery::default()
        }
    }
    fn draft(name: &str, category_id: Option<i64>) -> CatalogProviderDraft {
        CatalogProviderDraft {
            name: name.to_string(),
            category_id,
            ..CatalogProviderDraft::default()
        }
    }
    #[test]
    fn create_and_update_validate_names_slugs_and_platforms() {
        let database = Database::open_in_memory().unwrap();
        let service = CatalogService::connect(database);
        let created = service
            .create_provider(CatalogKind::Wallet, draft("Acme", Some(2)))
            .unwrap();
        assert_eq!(created.slug, "acme");
        assert_eq!(created.category_name.as_deref(), Some("Software wallet"));
        let duplicate = service
            .create_provider(CatalogKind::Wallet, draft("acme", None))
            .unwrap_err();
        assert!(matches!(
            duplicate,
            CatalogServiceError::DuplicateName { .. }
        ));
        let duplicate_slug = service
            .create_provider(
                CatalogKind::Wallet,
                CatalogProviderDraft {
                    name: "Another".to_string(),
                    slug: Some("acme".to_string()),
                    ..CatalogProviderDraft::default()
                },
            )
            .unwrap_err();
        assert!(matches!(
            duplicate_slug,
            CatalogServiceError::DuplicateSlug { .. }
        ));
        let updated = service
            .update_provider(
                CatalogKind::Wallet,
                created.id,
                CatalogProviderDraft {
                    name: "Acme Renamed".to_string(),
                    slug: Some("acme".to_string()),
                    category_id: Some(3),
                    custody_model: Some(CustodyModel::SelfCustody),
                    platform: Some(WalletPlatform::Software),
                    brand_color: Some("#abc".to_string()),
                },
            )
            .unwrap();
        assert_eq!(updated.name, "Acme Renamed");
        assert_eq!(updated.slug, "acme");
        assert_eq!(updated.brand_color, Some("#AABBCC".to_string()));
        let locked = service
            .update_provider(
                CatalogKind::Wallet,
                created.id,
                CatalogProviderDraft {
                    slug: Some("acme-nuevo".to_string()),
                    ..draft("Acme Renamed", None)
                },
            )
            .unwrap_err();
        assert!(matches!(locked, CatalogServiceError::Validation(_)));
        let platform = service
            .create_provider(
                CatalogKind::Exchange,
                CatalogProviderDraft {
                    name: "Not a wallet".to_string(),
                    platform: Some(WalletPlatform::Software),
                    ..CatalogProviderDraft::default()
                },
            )
            .unwrap_err();
        assert!(matches!(platform, CatalogServiceError::Validation(_)));
    }
    #[test]
    fn provider_addresses_are_validated_and_include_zero_balance_rows(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let database = Database::open_in_memory()?;
        let service = CatalogService::connect(database.clone());
        let wallet = service.create_provider(CatalogKind::Wallet, draft("Vault", None))?;
        let exchange = service.create_provider(CatalogKind::Exchange, draft("Desk", None))?;
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qservice-exchange".to_string(),
                exchange_id: Some(exchange.id),
                ..StoredAddress::default()
            },
        )?;
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qservice-wallet".to_string(),
                wallet_id: Some(wallet.id),
                ..StoredAddress::default()
            },
        )?;
        let exchange_rows = service.list_provider_addresses(CatalogKind::Exchange, exchange.id)?;
        assert_eq!(
            exchange_rows
                .iter()
                .map(|row| row.address.as_str())
                .collect::<Vec<_>>(),
            ["bc1qservice-exchange"]
        );
        assert_eq!(exchange_rows[0].chain_funded_txo_sum, 0);
        let wallet_rows = service.list_provider_addresses(CatalogKind::Wallet, wallet.id)?;
        assert_eq!(
            wallet_rows
                .iter()
                .map(|row| row.address.as_str())
                .collect::<Vec<_>>(),
            ["bc1qservice-wallet"]
        );
        match service.list_provider_addresses(CatalogKind::Exchange, 999_999) {
            Err(CatalogServiceError::NotFound(message)) => {
                assert_eq!(message, "The exchange provider was not found.");
            }
            other => panic!("missing exchange provider was not rejected: {other:?}"),
        }
        match service.list_provider_addresses(CatalogKind::Wallet, 999_999) {
            Err(CatalogServiceError::NotFound(message)) => {
                assert_eq!(message, "The wallet provider was not found.");
            }
            other => panic!("missing wallet provider was not rejected: {other:?}"),
        }
        Ok(())
    }
    #[test]
    fn listings_reject_platform_sorting_for_exchanges_and_clamp_pages() {
        assert_eq!(MAX_PAGE_SIZE, 500);
        let database = Database::open_in_memory().unwrap();
        let service = CatalogService::connect(database);
        let mut exchange_query = query();
        exchange_query.sort_by = Some("platform".to_string());
        assert!(matches!(
            service.list_providers(CatalogKind::Exchange, &exchange_query),
            Err(CatalogServiceError::Validation(_))
        ),);
        let mut wallet_query = query();
        wallet_query.page_size = 0;
        wallet_query.sort_by = Some("platform".to_string());
        let page = service
            .list_providers(CatalogKind::Wallet, &wallet_query)
            .unwrap();
        assert_eq!(page.page.items.len(), 1);
        assert_eq!(page.totals.providers, 18);
    }
    #[test]
    fn deletion_requires_confirmation_only_when_related_rows_exist() {
        let database = Database::open_in_memory().unwrap();
        let service = CatalogService::connect(database.clone());
        let created = service
            .create_provider(CatalogKind::Wallet, draft("Acme", Some(2)))
            .unwrap();
        let outcome = service
            .delete_providers(
                CatalogKind::Wallet,
                &CatalogBulkTarget::Selection {
                    ids: vec![created.id],
                },
                false,
            )
            .unwrap();
        assert!(matches!(outcome, CatalogDeleteOutcome::Deleted(_)));
        address_repository::insert_address(
            &database,
            &StoredAddress {
                address: "bc1qseeded".to_string(),
                exchange_id: Some(1),
                ..StoredAddress::default()
            },
        )
        .unwrap();
        let seeded = service
            .delete_providers(
                CatalogKind::Exchange,
                &CatalogBulkTarget::Selection { ids: vec![1] },
                false,
            )
            .unwrap();
        assert!(matches!(
            seeded,
            CatalogDeleteOutcome::ConfirmationRequired(_)
        ));
    }
    #[test]
    fn category_crud_and_cascade_preview() {
        let database = Database::open_in_memory().unwrap();
        let service = CatalogService::connect(database);
        let category = service
            .create_category(CatalogKind::Wallet, "Test category")
            .unwrap();
        assert_eq!(category.provider_count, 0);
        assert!(service
            .create_category(CatalogKind::Wallet, "test CATEGORY")
            .is_err());
        let renamed = service
            .rename_category(CatalogKind::Wallet, category.id, "Renamed")
            .unwrap();
        assert_eq!(renamed.name, "Renamed");
        let preview = service
            .delete_category_preview(CatalogKind::Wallet, category.id)
            .unwrap();
        assert_eq!(preview.category_count, 1);
        assert_eq!(preview.provider_count, 0);
        let outcome = service
            .delete_category(CatalogKind::Wallet, category.id, false)
            .unwrap();
        assert!(matches!(outcome, CatalogDeleteOutcome::Deleted(_)));
    }
    #[test]
    fn delete_all_preview_and_delete_cover_every_provider_of_kind() {
        let service = CatalogService::connect(Database::open_in_memory().unwrap()); // allow-unwrap: test setup.
        let preview = service
            .delete_preview(CatalogKind::Wallet, &CatalogBulkTarget::All)
            .unwrap(); // allow-unwrap: test setup.
        assert!(preview.provider_count >= 18);
        let outcome = service
            .delete_providers(CatalogKind::Wallet, &CatalogBulkTarget::All, true)
            .unwrap(); // allow-unwrap: test setup.
        match outcome {
            CatalogDeleteOutcome::Deleted(summary) => {
                assert_eq!(summary.provider_count, preview.provider_count);
            }
            CatalogDeleteOutcome::ConfirmationRequired(_) => {
                panic!("cascade delete must not require confirmation");
            }
        }
    }
    #[test]
    fn csv_preview_and_import_agree() {
        let database = Database::open_in_memory().unwrap();
        let service = CatalogService::connect(database);
        let csv = "name,category,custody_model,platform,brand_color\n\
                   Acme,Unknown category,self-custody,hardware,#abc\n\
                   Beta,Hardware wallet,self-custody,hardware,\n\
                   Acme,Unknown category,,\n";
        let preview = service.preview_import(CatalogKind::Wallet, csv).unwrap();
        assert_eq!(preview.total_rows, 3);
        assert_eq!(preview.valid_rows, 2);
        assert_eq!(preview.duplicate_rows, 1);
        assert_eq!(preview.uncategorized_rows, 1);
        assert_eq!(preview.unknown_categories, ["Unknown category"]);
        let summary = service.import_csv(CatalogKind::Wallet, csv).unwrap();
        assert_eq!(summary.created, 2);
        assert_eq!(summary.skipped_duplicates, 1);
        assert_eq!(summary.invalid_rows, 0);
        assert_eq!(summary.uncategorized_rows, 1);
        let page = service
            .list_providers(
                CatalogKind::Wallet,
                &TableQuery {
                    page_size: 100,
                    ..TableQuery::default()
                },
            )
            .unwrap();
        let acme = page
            .page
            .items
            .iter()
            .find(|item| item.name == "Acme")
            .unwrap();
        assert_eq!(acme.category_id, None);
    }
    fn collecting_reporter() -> (
        crate::application::ProgressReporter,
        std::sync::Arc<std::sync::Mutex<Vec<crate::domain::ProgressUpdate>>>,
    ) {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&seen);
        let reporter = crate::application::ProgressReporter::new(move |update| {
            if let Ok(mut updates) = sink.lock() {
                updates.push(update);
            }
        });
        (reporter, seen)
    }
    fn collected(
        seen: &std::sync::Arc<std::sync::Mutex<Vec<crate::domain::ProgressUpdate>>>,
    ) -> Vec<crate::domain::ProgressUpdate> {
        seen.lock()
            .map(|updates| updates.clone())
            .unwrap_or_default()
    }
    #[test]
    fn csv_import_and_preview_report_row_progress() {
        let database = Database::open_in_memory().unwrap(); // allow-unwrap: test setup.
        let (reporter, seen) = collecting_reporter();
        let service = CatalogService::connect(database).with_progress(reporter);
        let csv = "name,category,custody_model,platform,brand_color\n\
                   Acme,Unknown category,self-custody,hardware,#abc\n\
                   Beta,Hardware wallet,self-custody,hardware,\n\
                   Acme,Unknown category,,\n";
        let preview = service.preview_import(CatalogKind::Wallet, csv).unwrap(); // allow-unwrap: test setup.
        assert_eq!(preview.total_rows, 3);
        use crate::domain::ProgressUpdate;
        assert_eq!(
            collected(&seen),
            vec![
                ProgressUpdate::indeterminate(),
                ProgressUpdate::determinate(0, 3),
                ProgressUpdate::determinate(1, 3),
                ProgressUpdate::determinate(2, 3),
                ProgressUpdate::determinate(3, 3),
            ]
        );
        if let Ok(mut updates) = seen.lock() {
            updates.clear();
        }
        let summary = service.import_csv(CatalogKind::Wallet, csv).unwrap(); // allow-unwrap: test setup.
        assert_eq!(summary.created, 2);
        assert_eq!(
            collected(&seen),
            vec![
                ProgressUpdate::indeterminate(),
                ProgressUpdate::determinate(0, 3),
                ProgressUpdate::determinate(1, 3),
                ProgressUpdate::determinate(2, 3),
                ProgressUpdate::determinate(3, 3),
                ProgressUpdate::determinate(3, 3),
            ]
        );
    }
}
