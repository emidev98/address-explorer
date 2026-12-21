//! Data management use cases shared by the native controllers and the worker.
//!
//! The vault owns the database bytes and the operation guard; this service
//! keeps the controller a transport adapter and runs derivations on the
//! blocking pool behind the shared Argon2 gate.

use crate::application::encryption::run_crypto;
use crate::application::ProgressReporter;
use crate::data::encryption::EncryptionError;
use crate::data::vault;
use crate::domain::secret::SecretString;
use crate::domain::ProgressUpdate;

/// Export an encrypted backup with a separate passphrase.
pub async fn export_encrypted(
    passphrase: SecretString,
    progress: ProgressReporter,
) -> Result<Vec<u8>, EncryptionError> {
    run_crypto(move || {
        let mut report = |completed, total| progress.report(ProgressUpdate { completed, total });
        vault::export_encrypted(passphrase.as_str(), &mut report)
    })
    .await
}

/// Import an encrypted or plaintext backup.
pub async fn import_encrypted(
    bytes: Vec<u8>,
    passphrase: SecretString,
    progress: ProgressReporter,
) -> Result<(), EncryptionError> {
    run_crypto(move || {
        let mut report = |completed, total| progress.report(ProgressUpdate { completed, total });
        vault::import_encrypted(&bytes, passphrase.as_str(), &mut report).map(|_| ())
    })
    .await
}

/// Reset the database to its bundled defaults. The vault owns the operation
/// guard, so the service does not nest a second one.
pub fn clear(progress: ProgressReporter) -> Result<(), EncryptionError> {
    let mut report = |completed, total| progress.report(ProgressUpdate { completed, total });
    vault::reset_to_defaults_with_progress(&mut report).map(|_| ())
}
