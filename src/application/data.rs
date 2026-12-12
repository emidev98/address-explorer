//! Data management use cases shared by the native controllers and the worker.
//!
//! The vault owns the database bytes and the operation guard; this service
//! keeps the controller a transport adapter.

use crate::data::encryption::EncryptionError;
use crate::data::vault;

/// Export an encrypted backup with a separate passphrase.
pub fn export_encrypted(passphrase: &str) -> Result<Vec<u8>, EncryptionError> {
    vault::export_encrypted(passphrase)
}

/// Import an encrypted or plaintext backup.
pub fn import_encrypted(bytes: &[u8], passphrase: &str) -> Result<(), EncryptionError> {
    vault::import_encrypted(bytes, passphrase).map(|_| ())
}

/// Reset the database to its bundled defaults under one operation guard.
pub fn clear() -> Result<(), EncryptionError> {
    let _operation = vault::begin_operation()?;
    vault::reset_to_defaults().map(|_| ())
}
