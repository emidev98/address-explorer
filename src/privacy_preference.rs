//! Device-local privacy preference.
//!
//! Privacy mode is a view preference for this browser or app installation, not
//! backend data. Native builds keep a small versioned file next to the backend
//! preference; wasm builds use this origin's local storage. Missing or invalid
//! values fall back to off.
use serde::{Deserialize, Serialize};
const VERSION: u8 = 1;
#[cfg(target_arch = "wasm32")]
const WEB_KEY: &str = "address-explorer.privacy-mode";
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct StoredPrivacyPreference {
    version: u8,
    enabled: bool,
}
fn encode(enabled: bool) -> Result<String, String> {
    serde_json::to_string(&StoredPrivacyPreference {
        version: VERSION,
        enabled,
    })
    .map_err(|error| format!("Could not serialize the privacy preference: {error}"))
}
fn decode(text: &str) -> Option<bool> {
    let stored: StoredPrivacyPreference = serde_json::from_str(text).ok()?;
    (stored.version == VERSION).then_some(stored.enabled)
}
/// Read the device-local privacy preference. Invalid or missing values are off.
pub fn load() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        let Some(storage) =
            web_sys::window().and_then(|window| window.local_storage().ok().flatten())
        else {
            return false;
        };
        let Ok(Some(text)) = storage.get_item(WEB_KEY) else {
            return false;
        };
        decode(&text).unwrap_or(false)
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let Some(path) = preference_path() else {
            return false;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return false;
        };
        decode(&text).unwrap_or(false)
    }
}
/// Persist the device-local privacy preference.
pub fn save(enabled: bool) -> Result<(), String> {
    let text = encode(enabled)?;
    #[cfg(target_arch = "wasm32")]
    {
        let Some(storage) =
            web_sys::window().and_then(|window| window.local_storage().ok().flatten())
        else {
            return Err("Browser storage is unavailable.".to_string());
        };
        storage
            .set_item(WEB_KEY, &text)
            .map_err(|_| "Could not save the preference in browser storage.".to_string())
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let Some(path) = preference_path() else {
            return Err("Could not determine the application-data directory.".to_string());
        };
        if let Some(parent) = path.parent() {
            if let Err(error) = crate::security::files::ensure_private_dir(parent) {
                eprintln!(
                    "could not create privacy preference directory {}: {error}",
                    parent.display()
                );
                return Err("Could not create the preference directory.".to_string());
            }
        }
        crate::security::files::write_private(&path, text.as_bytes()).map_err(|error| {
            eprintln!("could not write {}: {error}", path.display());
            "Could not save the preference file.".to_string()
        })
    }
}
#[cfg(not(target_arch = "wasm32"))]
fn preference_path() -> Option<std::path::PathBuf> {
    if let Ok(path) = std::env::var("PRIVACY_PREFERENCE_PATH") {
        let path = path.trim();
        if !path.is_empty() {
            return Some(std::path::PathBuf::from(path));
        }
    }
    dirs::data_dir().map(|directory| directory.join("address-explorer").join("privacy.json"))
}
#[cfg(test)]
mod tests {
    use super::{decode, encode};
    #[test]
    fn encoded_preferences_round_trip() {
        for enabled in [false, true] {
            let encoded = encode(enabled).expect("encode preference"); // allow-unwrap: test setup.
            assert_eq!(decode(&encoded), Some(enabled));
        }
    }
    #[test]
    fn missing_invalid_and_unsupported_values_fall_back_to_off() {
        assert_eq!(decode("not json"), None);
        assert_eq!(decode(r#"{"version":1}"#), None);
        assert_eq!(decode(r#"{"version":2,"enabled":true}"#), None);
    }
}
