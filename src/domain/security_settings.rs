//! Security policy shared by every backend.
//!
//! Only the password minimum, backup maximum, and external transport bounds are
//! stored per database. The remaining protections are compiled into their
//! consumers and cannot be weakened by a saved row.
#![cfg_attr(not(feature = "server"), allow(dead_code))]

use serde::{Deserialize, Serialize};

/// One validated security policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecuritySettings {
    pub password_min_length: u8,
    pub max_backup_bytes: u64,
    pub external_timeout_secs: u64,
    pub external_response_max_bytes: u64,
}

impl Default for SecuritySettings {
    fn default() -> Self {
        Self {
            password_min_length: 12,
            max_backup_bytes: 128 * 1024 * 1024,
            external_timeout_secs: 30,
            external_response_max_bytes: 8 * 1024 * 1024,
        }
    }
}

impl SecuritySettings {
    /// Fill missing or unknown fields with defaults. Used when reading older
    /// rows and when the stored JSON is incomplete.
    pub fn with_defaults(mut self) -> Self {
        let defaults = Self::default();
        if !(MIN_PASSWORD_MIN_LENGTH..=MAX_PASSWORD_MIN_LENGTH)
            .contains(&(self.password_min_length as u64))
        {
            self.password_min_length = defaults.password_min_length;
        }
        self.max_backup_bytes = clamp(self.max_backup_bytes, MIN_BACKUP_BYTES, MAX_BACKUP_BYTES);
        self.external_timeout_secs = clamp(
            self.external_timeout_secs,
            MIN_EXTERNAL_TIMEOUT_SECS,
            MAX_EXTERNAL_TIMEOUT_SECS,
        );
        self.external_response_max_bytes = clamp(
            self.external_response_max_bytes,
            MIN_RESPONSE_BYTES,
            MAX_RESPONSE_BYTES,
        );
        self
    }

    /// Reject values outside the safe ranges. Called by every save path so a
    /// malformed client cannot persist an unsafe policy.
    pub fn validate(&self) -> Result<(), SecuritySettingsError> {
        check_range(
            "password minimum length",
            self.password_min_length as u64,
            MIN_PASSWORD_MIN_LENGTH,
            MAX_PASSWORD_MIN_LENGTH,
        )?;
        check_range(
            "maximum imported backup",
            self.max_backup_bytes,
            MIN_BACKUP_BYTES,
            MAX_BACKUP_BYTES,
        )?;
        check_range(
            "external request timeout",
            self.external_timeout_secs,
            MIN_EXTERNAL_TIMEOUT_SECS,
            MAX_EXTERNAL_TIMEOUT_SECS,
        )?;
        check_range(
            "external response cap",
            self.external_response_max_bytes,
            MIN_RESPONSE_BYTES,
            MAX_RESPONSE_BYTES,
        )?;
        Ok(())
    }

    /// Largest JSON request body that can carry the configured backup.
    #[allow(dead_code)] // Used by the pure-server body limit; kept for desktop/mobile parity.
    pub fn max_backup_request_bytes(&self) -> u64 {
        let base64 = self.max_backup_bytes.saturating_add(2) / 3 * 4;
        base64.saturating_add(64 * 1024)
    }
}

/// Validation failure of one or more security policy fields.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecuritySettingsError {
    #[error("{0}")]
    Message(String),
}

fn clamp<T: Ord>(value: T, min: T, max: T) -> T {
    value.max(min).min(max)
}

fn check_range(field: &str, value: u64, min: u64, max: u64) -> Result<(), SecuritySettingsError> {
    if (min..=max).contains(&value) {
        return Ok(());
    }
    Err(SecuritySettingsError::Message(format!(
        "the {field} must be between {min} and {max}"
    )))
}

/// Invalid password input.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PasswordError {
    /// The password is blank.
    #[error("the password must not be empty")]
    Empty,
    /// The password is shorter than the configured minimum.
    #[error("the password must contain at least {0} characters")]
    TooShort(u8),
    /// The password exceeds the storage cap.
    #[error("the password must not exceed 1024 bytes")]
    TooLong,
}
impl From<PasswordError> for String {
    fn from(value: PasswordError) -> Self {
        value.to_string()
    }
}
/// Enforce the configured password length without imposing composition rules.
pub fn validate_password(password: &str, min_length: u8) -> Result<(), PasswordError> {
    if password.trim().is_empty() {
        return Err(PasswordError::Empty);
    }
    if password.chars().count() < min_length as usize {
        return Err(PasswordError::TooShort(min_length));
    }
    if password.len() > 1024 {
        return Err(PasswordError::TooLong);
    }
    Ok(())
}

pub const MIN_PASSWORD_MIN_LENGTH: u64 = 12;
pub const MAX_PASSWORD_MIN_LENGTH: u64 = 64;
pub const MIN_BACKUP_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_BACKUP_BYTES: u64 = 512 * 1024 * 1024;
pub const MIN_EXTERNAL_TIMEOUT_SECS: u64 = 5;
pub const MAX_EXTERNAL_TIMEOUT_SECS: u64 = 120;
pub const MIN_RESPONSE_BYTES: u64 = 1024 * 1024;
pub const MAX_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_security_contract() {
        let settings = SecuritySettings::default();
        assert_eq!(settings.password_min_length, 12);
        assert_eq!(settings.max_backup_bytes, 128 * 1024 * 1024);
        assert_eq!(settings.external_timeout_secs, 30);
        assert_eq!(settings.external_response_max_bytes, 8 * 1024 * 1024);
    }

    #[test]
    fn validation_rejects_unsafe_values() {
        assert!(SecuritySettings {
            password_min_length: 8,
            ..SecuritySettings::default()
        }
        .validate()
        .is_err());
        assert!(SecuritySettings {
            max_backup_bytes: 2 * 1024 * 1024 * 1024,
            ..SecuritySettings::default()
        }
        .validate()
        .is_err());
        assert!(SecuritySettings {
            external_timeout_secs: 1,
            ..SecuritySettings::default()
        }
        .validate()
        .is_err());
        assert!(SecuritySettings {
            external_response_max_bytes: 1,
            ..SecuritySettings::default()
        }
        .validate()
        .is_err());
    }

    #[test]
    fn loading_clamps_corrupt_values() {
        let settings = SecuritySettings {
            password_min_length: 1,
            max_backup_bytes: 1,
            external_timeout_secs: 1,
            external_response_max_bytes: 1,
        }
        .with_defaults();
        assert_eq!(settings.password_min_length, 12);
        assert_eq!(settings.max_backup_bytes, MIN_BACKUP_BYTES);
        assert_eq!(settings.external_timeout_secs, MIN_EXTERNAL_TIMEOUT_SECS);
        assert_eq!(settings.external_response_max_bytes, MIN_RESPONSE_BYTES);
    }

    #[test]
    fn password_policy_enforces_length_without_composition_rules() {
        assert_eq!(
            validate_password("short", 12),
            Err(PasswordError::TooShort(12))
        );
        assert!(validate_password("twelve chars", 12).is_ok());
        assert_eq!(
            validate_password("            ", 12),
            Err(PasswordError::Empty)
        );
        assert_eq!(
            validate_password(&"x".repeat(1025), 12),
            Err(PasswordError::TooLong)
        );
    }

    #[test]
    fn backup_request_cap_covers_base64_overhead() {
        let settings = SecuritySettings::default();
        assert!(settings.max_backup_request_bytes() > settings.max_backup_bytes);
    }

    #[test]
    fn policy_json_has_only_the_four_editable_fields() {
        let value = serde_json::to_value(SecuritySettings::default()).unwrap(); // allow-unwrap: test setup.
        assert_eq!(value.as_object().map(serde_json::Map::len), Some(4));
    }

    #[test]
    fn older_policy_json_with_removed_fields_still_loads() {
        let mut value = serde_json::to_value(SecuritySettings {
            password_min_length: 16,
            max_backup_bytes: 64 * 1024 * 1024,
            external_timeout_secs: 10,
            external_response_max_bytes: 2 * 1024 * 1024,
        })
        .unwrap(); // allow-unwrap: test setup.
        for key in [
            "max_json_body_bytes",
            "session_token_bytes",
            "max_concurrent_argon2",
            "unlock_failure_threshold",
            "unlock_backoff_secs",
            "api_requests_per_minute",
            "api_rate_burst",
            "export_file_mode",
            "stale_temp_cleanup_hours",
        ] {
            value[key] = serde_json::json!(1);
        }
        let parsed: SecuritySettings = serde_json::from_value(value).unwrap(); // allow-unwrap: test setup.
        assert_eq!(parsed.password_min_length, 16);
        assert_eq!(parsed.max_backup_bytes, 64 * 1024 * 1024);
        assert_eq!(parsed.external_timeout_secs, 10);
        assert_eq!(parsed.external_response_max_bytes, 2 * 1024 * 1024);
    }
}
