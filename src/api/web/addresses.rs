//! Browser wrappers for the address endpoints.

use crate::domain::address::{
    AddressBulkTarget, AddressIndexingMode, AddressOverview, AddressOverviewQuery,
    AddressSaveOutcome, StoredAddress,
};
use crate::domain::cost_basis::{AddressCostBasis, AddressCostBasisQuery};
use dioxus_fullstack_core::ServerFnError;

pub async fn address_cost_basis_api(
    query: AddressCostBasisQuery,
) -> Result<AddressCostBasis, ServerFnError> {
    crate::web_post_body!(
        "addresses.cost_basis",
        "/api/addresses/cost-basis",
        { "query": query }
    )
}

pub async fn addresses_overview_api(
    query: AddressOverviewQuery,
) -> Result<AddressOverview, ServerFnError> {
    crate::web_post_body!("addresses.overview", "/api/addresses/overview", { "query": query })
}

pub async fn validate_address_api(address: String) -> Result<String, ServerFnError> {
    crate::web_post_body!("addresses.validate", "/api/addresses/validate", { "address": address })
}

pub async fn save_address_api(
    address: String,
    description: Option<String>,
    exchange_id: Option<i64>,
    wallet_id: Option<i64>,
    indexing: AddressIndexingMode,
) -> Result<AddressSaveOutcome, ServerFnError> {
    crate::web_post_body!(
        "addresses.save",
        "/api/addresses",
        {
            "address": address,
            "description": description,
            "exchange_id": exchange_id,
            "wallet_id": wallet_id,
            "indexing": indexing
        }
    )
}

pub async fn update_address_api(
    address: String,
    description: Option<String>,
    exchange_id: Option<i64>,
    wallet_id: Option<i64>,
) -> Result<StoredAddress, ServerFnError> {
    let path = format!("/api/addresses/{address}");
    crate::web_put_body!(
        "addresses.update",
        &path,
        {
            "address": address,
            "description": description,
            "exchange_id": exchange_id,
            "wallet_id": wallet_id
        }
    )
}

pub async fn delete_addresses_api(target: AddressBulkTarget) -> Result<usize, ServerFnError> {
    crate::web_post_body!("addresses.delete", "/api/addresses/delete", { "target": target })
}
