//! Encryption service: password setup, unlock/lock, idle timeout, and the
//! destructive lost-password reset.
//!
//! The queue, unlock backoff, token issuance, and platform branch live here so
//! the controller stays a transport adapter.

use crate::backend::pure_server;
use crate::data::encryption::EncryptionError;
use crate::data::vault;
use crate::domain::encryption::{EncryptionStatus, IdleTimeout, UnlockResult};
use crate::domain::secret::SecretString;
use crate::security::{policy, rate_limit, session};

pub type EncryptionResult = Result<EncryptionStatus, EncryptionError>;

pub fn status() -> EncryptionResult {
    vault::status()
}

pub fn lock() -> EncryptionResult {
    vault::lock()
}

pub fn touch() -> Result<(), EncryptionError> {
    vault::touch()
}

pub fn save_idle_timeout(timeout: IdleTimeout) -> EncryptionResult {
    vault::save_idle_timeout(timeout)
}

/// Derive on the blocking pool while the shared Argon2 gate bounds memory.
pub(crate) async fn run_crypto<T, F>(operation: F) -> Result<T, EncryptionError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, EncryptionError> + Send + 'static,
{
    let gate = policy::argon2_gate();
    let permit = gate
        .acquire_owned()
        .await
        .map_err(|_| EncryptionError::Message("the encryption work queue is unavailable".into()))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        operation()
    })
    .await
    .map_err(|error| EncryptionError::Message(format!("the encryption worker failed: {error}")))?
}

fn check_unlock_backoff() -> Result<(), EncryptionError> {
    if !pure_server() {
        return Ok(());
    }
    rate_limit::unlock_allowed().map_err(|seconds| {
        EncryptionError::Message(format!(
            "too many failed unlock attempts; retry in {seconds} seconds"
        ))
    })
}

fn record_failure() {
    if pure_server() {
        rate_limit::record_unlock_failure();
    }
}

fn record_success() {
    if pure_server() {
        rate_limit::record_unlock_success();
    }
}

fn finish(status: EncryptionStatus) -> Result<UnlockResult, EncryptionError> {
    if pure_server() {
        let token = session::issue().map_err(EncryptionError::Session)?;
        Ok(UnlockResult::with_token(status, token))
    } else {
        Ok(UnlockResult::local(status))
    }
}

/// Encrypt the active plaintext database with a new password.
pub async fn setup(password: SecretString) -> Result<UnlockResult, EncryptionError> {
    check_unlock_backoff()?;
    match run_crypto(move || vault::setup(password.as_str())).await {
        Ok(status) => {
            record_success();
            finish(status)
        }
        Err(error) => {
            record_failure();
            Err(error)
        }
    }
}

/// Unlock the active encrypted database with the user's password.
pub async fn unlock(password: SecretString) -> Result<UnlockResult, EncryptionError> {
    check_unlock_backoff()?;
    match run_crypto(move || vault::unlock(password.as_str())).await {
        Ok(status) => {
            record_success();
            finish(status)
        }
        Err(error) => {
            record_failure();
            Err(error)
        }
    }
}

/// Re-encrypt the database under a new password.
pub async fn change_password(
    current_password: SecretString,
    new_password: SecretString,
) -> Result<UnlockResult, EncryptionError> {
    check_unlock_backoff()?;
    match run_crypto(move || {
        vault::change_password(current_password.as_str(), new_password.as_str())
    })
    .await
    {
        Ok(status) => {
            record_success();
            finish(status)
        }
        Err(error) => {
            if matches!(error, EncryptionError::WrongPassword) {
                record_failure();
            }
            Err(error)
        }
    }
}

/// Erase the active database after the caller typed the confirmation.
///
/// A pure network server refuses a locked reset; desktop and mobile erase
/// immediately because the operator is at the machine.
pub fn reset(confirmation: &str) -> Result<UnlockResult, EncryptionError> {
    if confirmation.trim() != "ERASE" {
        return Err(EncryptionError::Message(
            "type ERASE to confirm erasing the encrypted database".into(),
        ));
    }
    if pure_server() {
        let status = vault::status()?;
        if status.locked || !status.configured {
            return Err(EncryptionError::Message(
                "reset_locked: run `address-explorer reset-vault` on the server host".into(),
            ));
        }
        finish(vault::reset_to_defaults()?)
    } else {
        finish(vault::reset()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_requires_the_erase_confirmation() {
        assert!(matches!(
            reset("erase"),
            Err(EncryptionError::Message(message)) if message.starts_with("type ERASE")
        ));
    }
}
