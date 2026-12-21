//! Data management endpoints for the active local or remote database.
use crate::application::data as data_service;
use crate::domain::secret::SecretString;
use base64::Engine;
use dioxus::prelude::*;

/// Export an encrypted SQLCipher backup with a separate passphrase.
#[server]
#[post("/api/data/export-encrypted")]
pub async fn export_encrypted_data_api(passphrase: SecretString) -> Result<String, ServerFnError> {
    remote_post_with_timeout!(
        __api_activity,
        "/api/data/export-encrypted",
        [],
        [],
        [passphrase],
        crate::api::remote::DATA_TRANSFER_TIMEOUT
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    let bytes = data_service::export_encrypted(passphrase, progress)
        .await
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// Import an Address Explorer backup. Encrypted SQLCipher backups use their
/// backup passphrase; plaintext SQLite backups are imported into the encrypted
/// database without one.
#[server]
#[post("/api/data/import-encrypted")]
pub async fn import_encrypted_data_api(
    file: String,
    passphrase: SecretString,
) -> Result<(), ServerFnError> {
    remote_post_with_timeout!(
        __api_activity,
        "/api/data/import-encrypted",
        [],
        [],
        [file, passphrase],
        crate::api::remote::DATA_TRANSFER_TIMEOUT
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(file.trim())
        .map_err(|_| ServerFnError::new("the backup upload is not valid base64 data"))?;
    crate::application::data::import_encrypted(bytes, passphrase, progress)
        .await
        .map_err(|error| ServerFnError::new(error.to_string()))
}

/// Reset the active database to its bundled defaults.
#[server]
#[post("/api/data/clear")]
pub async fn clear_data_api() -> Result<(), ServerFnError> {
    remote_post_with_timeout!(
        __api_activity,
        "/api/data/clear",
        [],
        [],
        [],
        crate::api::remote::DATA_TRANSFER_TIMEOUT
    );
    let progress = crate::request_activity::guard_reporter(&__api_activity);
    data_service::clear(progress).map_err(|error| ServerFnError::new(error.to_string()))
}
