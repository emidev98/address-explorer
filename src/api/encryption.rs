//! Encryption endpoints for the active local or remote database.

#[cfg(feature = "server")]
use crate::application::encryption;
use crate::domain::encryption::{EncryptionStatus, IdleTimeout, UnlockResult};
use crate::domain::secret::SecretString;
use dioxus::prelude::*;

fn password_transport_error() -> Option<String> {
    crate::backend::remote_password_transport_error()
}

/// Read the active database encryption status.
#[server]
#[get("/api/encryption/status")]
pub async fn get_encryption_status_api() -> Result<EncryptionStatus, ServerFnError> {
    remote_get!("/api/encryption/status", [], []);
    encryption::status().map_err(|error| ServerFnError::new(error.to_string()))
}

/// Encrypt the active plaintext database with a new password.
#[server]
#[post("/api/encryption/setup")]
pub async fn setup_encryption_api(password: SecretString) -> Result<UnlockResult, ServerFnError> {
    if let Some(error) = password_transport_error() {
        return Err(ServerFnError::new(error));
    }
    #[cfg(feature = "remote-backend")]
    let password_value = password.as_str();
    remote_post_session!("/api/encryption/setup", { "password": password_value });
    encryption::setup(password)
        .await
        .map_err(|error| ServerFnError::new(error.to_string()))
}

/// Unlock the active encrypted database with the user's password.
#[server]
#[post("/api/encryption/unlock")]
pub async fn unlock_encryption_api(password: SecretString) -> Result<UnlockResult, ServerFnError> {
    if let Some(error) = password_transport_error() {
        return Err(ServerFnError::new(error));
    }
    #[cfg(feature = "remote-backend")]
    let password_value = password.as_str();
    remote_post_session!("/api/encryption/unlock", { "password": password_value });
    encryption::unlock(password)
        .await
        .map_err(|error| ServerFnError::new(error.to_string()))
}

/// Discard the in-memory key and lock the active database.
#[server]
#[post("/api/encryption/lock")]
pub async fn lock_encryption_api() -> Result<EncryptionStatus, ServerFnError> {
    remote_post!("/api/encryption/lock", [], [], []);
    encryption::lock().map_err(|error| ServerFnError::new(error.to_string()))
}

/// Extend the vault inactivity timer after user activity.
#[server]
#[post("/api/encryption/touch")]
pub async fn touch_encryption_api() -> Result<(), ServerFnError> {
    remote_post!("/api/encryption/touch", [], [], []);
    encryption::touch().map_err(|error| ServerFnError::new(error.to_string()))
}

/// Re-encrypt the database under a new password.
#[server]
#[post("/api/encryption/change-password")]
pub async fn change_encryption_password_api(
    current_password: SecretString,
    new_password: SecretString,
) -> Result<UnlockResult, ServerFnError> {
    if let Some(error) = password_transport_error() {
        return Err(ServerFnError::new(error));
    }
    #[cfg(feature = "remote-backend")]
    let current_value = current_password.as_str();
    #[cfg(feature = "remote-backend")]
    let new_value = new_password.as_str();
    remote_post_session!(
        "/api/encryption/change-password",
        { "current_password": current_value, "new_password": new_value }
    );
    encryption::change_password(current_password, new_password)
        .await
        .map_err(|error| ServerFnError::new(error.to_string()))
}

/// Persist the inactivity timeout for the vault key and the server session.
#[server]
#[post("/api/encryption/idle-timeout")]
pub async fn save_encryption_idle_timeout_api(
    timeout: IdleTimeout,
) -> Result<EncryptionStatus, ServerFnError> {
    remote_post!("/api/encryption/idle-timeout", [], [], [timeout]);
    encryption::save_idle_timeout(timeout).map_err(|error| ServerFnError::new(error.to_string()))
}

/// Erase the active database and return to the mandatory setup screen.
///
/// A pure network server refuses a locked reset remotely; its operator must run
/// the host CLI command. Local desktop and mobile vaults erase the database
/// immediately, even while locked. This removes the lost-password ransom window
/// while still honoring the typed ERASE confirmation.
#[server]
#[post("/api/encryption/reset")]
pub async fn reset_encrypted_database_api(
    confirmation: String,
) -> Result<UnlockResult, ServerFnError> {
    #[cfg(feature = "remote-backend")]
    let confirmation_value = confirmation.as_str();
    remote_post_session!(
        "/api/encryption/reset",
        { "confirmation": confirmation_value }
    );
    encryption::reset(&confirmation).map_err(|error| ServerFnError::new(error.to_string()))
}
