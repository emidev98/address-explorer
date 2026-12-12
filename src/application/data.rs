//! Data management use cases shared by the native controllers and the worker.
//!
//! The vault owns the database bytes and the operation guard; this service
//! keeps the controller a transport adapter and runs derivations on the
//! blocking pool behind the shared Argon2 gate.

use crate::application::encryption::run_crypto;
use crate::data::encryption::EncryptionError;
use crate::data::vault;
use crate::domain::secret::SecretString;

/// Export an encrypted backup with a separate passphrase.
pub async fn export_encrypted(passphrase: SecretString) -> Result<Vec<u8>, EncryptionError> {
    run_crypto(move || vault::export_encrypted(passphrase.as_str())).await
}

/// Import an encrypted or plaintext backup.
pub async fn import_encrypted(
    bytes: Vec<u8>,
    passphrase: SecretString,
) -> Result<(), EncryptionError> {
    run_crypto(move || vault::import_encrypted(&bytes, passphrase.as_str()).map(|_| ())).await
}

/// Reset the database to its bundled defaults. The vault owns the operation
/// guard, so the service does not nest a second one.
pub fn clear() -> Result<(), EncryptionError> {
    vault::reset_to_defaults().map(|_| ())
}
