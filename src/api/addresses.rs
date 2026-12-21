//! Address endpoints.
#[cfg(feature = "server")]
use super::open_database;
#[cfg(feature = "server")]
use crate::application::addresses::{self, AddressService, AddressServiceError};
#[cfg(feature = "server")]
use crate::application::cost_basis::AddressCostBasisService;
use crate::domain::address::{
    AddressBulkTarget, AddressOverview, AddressOverviewQuery, AddressSaveOutcome, StoredAddress,
};
use crate::domain::cost_basis::{AddressCostBasis, AddressCostBasisQuery};
use dioxus::prelude::*;
/// Addresses cost basis: holdings, priced coverage, cost basis, and warnings
/// of the requested scope in the requested display currency.
#[server]
#[post("/api/addresses/cost-basis")]
pub async fn address_cost_basis_api(
    query: AddressCostBasisQuery,
) -> Result<AddressCostBasis, ServerFnError> {
    remote_post!("/api/addresses/cost-basis", [], [], [query]);
    AddressCostBasisService::connect(open_database()?)
        .cost_basis(&query)
        .await
        .map_err(|error| ServerFnError::new(error.to_string()))
}
/// Addresses overview: every listed row sorted and scope-filtered in the
/// backend for the KPI cards and the holdings chart, the requested table
/// page, and the global KPI totals of the addresses page.
#[server]
#[post("/api/addresses/overview")]
pub async fn addresses_overview_api(
    query: AddressOverviewQuery,
) -> Result<AddressOverview, ServerFnError> {
    remote_post!("/api/addresses/overview", [], [], [query]);
    AddressService::connect(open_database()?)
        .addresses_overview(&query)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
/// Validate and canonicalize an address without storing it.
///
/// The import dialog calls this before pasting a clipboard value so invalid
/// text never reaches the dialog input.
#[server]
#[post("/api/addresses/validate")]
pub async fn validate_address_api(address: String) -> Result<String, ServerFnError> {
    remote_post!(__api_activity, "/api/addresses/validate", [], [], [address]);
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    let validated = addresses::validate_address(&address)
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    progress.determinate(1, 1);
    Ok(validated)
}
/// Import an address and index its transaction history.
///
/// The import is create-only: an address that is already stored yields
/// [`AddressSaveOutcome::Duplicate`] and is left untouched. Indexing never
/// fails the import: its outcome (complete, paused on a mempool rate limit,
/// or failed) rides along in the result.
#[server]
#[post("/api/addresses")]
pub async fn save_address_api(
    address: String,
    description: Option<String>,
    exchange_id: Option<i64>,
    wallet_id: Option<i64>,
) -> Result<AddressSaveOutcome, ServerFnError> {
    remote_post!(
        __api_activity,
        "/api/addresses",
        [],
        [],
        [address, description, exchange_id, wallet_id]
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    let result = AddressService::connect(open_database()?)
        .with_progress(progress)
        .import_address_and_sync(&address, description.as_deref(), exchange_id, wallet_id)
        .await;
    match result {
        Ok(imported) => Ok(AddressSaveOutcome::Imported(Box::new(imported))),
        Err(AddressServiceError::AlreadyExists) => Ok(AddressSaveOutcome::Duplicate),
        Err(error) => Err(ServerFnError::new(error.to_string())),
    }
}
/// Update the description and owner classification of a stored address.
///
/// This is the dialog's modify mode: the editable details change without
/// touching the mempool statistics. Changing the owner to an exchange
/// deletes the address's previously indexed on-chain transactions in the
/// same transaction; the provider-wide reverse search rebuilds only the
/// related ones.
#[server]
#[put("/api/addresses/:address")]
pub async fn update_address_api(
    address: String,
    description: Option<String>,
    exchange_id: Option<i64>,
    wallet_id: Option<i64>,
) -> Result<StoredAddress, ServerFnError> {
    remote_put!(
        __api_activity,
        "/api/addresses/{}",
        [address],
        [],
        [description, exchange_id, wallet_id]
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    AddressService::connect(open_database()?)
        .with_progress(progress)
        .update_address(&address, description.as_deref(), exchange_id, wallet_id)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
/// Delete several stored addresses and their cascaded transactions in one
/// transaction. Returns the number of deleted rows.
#[server]
#[post("/api/addresses/delete")]
pub async fn delete_addresses_api(target: AddressBulkTarget) -> Result<usize, ServerFnError> {
    remote_post!(__api_activity, "/api/addresses/delete", [], [], [target]);
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    AddressService::connect(open_database()?)
        .with_progress(progress)
        .delete_addresses(&target)
        .map_err(|error| ServerFnError::new(error.to_string()))
}
