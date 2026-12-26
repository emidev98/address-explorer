//! Presentation-side helpers that apply a [`ThemePreference`] to the
//! document. The types themselves live in `domain::theme`.
use crate::domain::theme::ThemePreference;
use base64::Engine;
use dioxus::prelude::*;
const FONT_ROBOTO: Asset = asset!("/assets/fonts/roboto-variable.woff2");
const FONT_FRAUNCES: Asset = asset!("/assets/fonts/fraunces-variable.woff2");
const FONT_INTER: Asset = asset!("/assets/fonts/inter-variable.woff2");
const FONT_PLEX_MONO_REGULAR: Asset = asset!("/assets/fonts/ibm-plex-mono-400.woff2");
const FONT_PLEX_MONO_MEDIUM: Asset = asset!("/assets/fonts/ibm-plex-mono-500.woff2");
/// Bundled backdrop image; embedding avoids a runtime request and keeps the
/// pure-server and offline web builds self-contained.
const APP_BACKGROUND_IMAGE: &[u8] =
    include_bytes!("../../assets/backgrounds/white-and-purple-abstract-painting.webp");
/// Render the bundled `@font-face` declarations once in the document head.
#[component]
pub fn FontFaces() -> Element {
    rsx! {
        document::Style { {font_face_css()} }
    }
}
/// Render the bundled backdrop data URL once in the document head.
#[component]
pub fn AppBackgroundStyle() -> Element {
    rsx! {
        document::Style { {app_background_css()} }
    }
}
/// Build the `:root` custom property that carries the bundled backdrop.
fn app_background_css() -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(APP_BACKGROUND_IMAGE);
    format!(":root {{ --app-background-image: url(\"data:image/webp;base64,{encoded}\"); }}")
}
/// Build the `@font-face` rules for the bundled families.
///
/// Roboto, Fraunces, and Inter are variable fonts, so one face covers every
/// weight. IBM Plex Mono is shipped as two static weights because that is how
/// the package publishes its Latin subset.
fn font_face_css() -> String {
    format!(
        r#"
@font-face {{
  font-family: "Roboto";
  src: url("{FONT_ROBOTO}") format("woff2");
  font-weight: 100 900;
  font-style: normal;
  font-display: swap;
}}
@font-face {{
  font-family: "Fraunces";
  src: url("{FONT_FRAUNCES}") format("woff2");
  font-weight: 100 900;
  font-style: normal;
  font-display: swap;
}}
@font-face {{
  font-family: "Inter";
  src: url("{FONT_INTER}") format("woff2");
  font-weight: 100 900;
  font-style: normal;
  font-display: swap;
}}
@font-face {{
  font-family: "IBM Plex Mono";
  src: url("{FONT_PLEX_MONO_REGULAR}") format("woff2");
  font-weight: 400;
  font-style: normal;
  font-display: swap;
}}
@font-face {{
  font-family: "IBM Plex Mono";
  src: url("{FONT_PLEX_MONO_MEDIUM}") format("woff2");
  font-weight: 500;
  font-style: normal;
  font-display: swap;
}}
"#,
    )
}
/// Build the inline script that selects the palette and appearance mode.
///
/// The script is safe to render in the document head because both values are
/// fixed identifiers from the enums above. Running it before the body is
/// parsed prevents a flash of the default theme when a stored preference is
/// different.
pub fn attribute_script(preference: ThemePreference) -> String {
    format!(
        "document.documentElement.dataset.theme = '{}'; \
         document.documentElement.dataset.mode = '{}';",
        preference.palette.as_str(),
        preference.mode.as_str(),
    )
}
/// Build the inline script that supplies the default palette and mode only
/// when the document does not have them yet. This keeps the boot and locked
/// screens on Ocean/Dark without overriding a stored preference that was
/// already applied.
pub fn default_attribute_script() -> String {
    let preference = ThemePreference::default();
    format!(
        "(() => {{ const root = document.documentElement; \
         if (!root.dataset.theme) root.dataset.theme = '{}'; \
         if (!root.dataset.mode) root.dataset.mode = '{}'; }})();",
        preference.palette.as_str(),
        preference.mode.as_str(),
    )
}

/// Apply a preference to the document root after the app has loaded.
pub fn apply(preference: ThemePreference) {
    document::eval(&attribute_script(preference));
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::theme::{ThemeMode, ThemePalette};
    #[test]
    fn attribute_script_sets_palette_and_mode() {
        let script = attribute_script(ThemePreference {
            palette: ThemePalette::Sumi,
            mode: ThemeMode::Dark,
        });
        assert!(script.contains("dataset.theme = 'sumi'"));
        assert!(script.contains("dataset.mode = 'dark'"));
    }
    #[test]
    fn default_theme_script_only_fills_missing_attributes() {
        let script = default_attribute_script();
        assert!(script.contains("if (!root.dataset.theme)"));
        assert!(script.contains("dataset.theme = 'ocean'"));
        assert!(script.contains("if (!root.dataset.mode)"));
        assert!(script.contains("dataset.mode = 'dark'"));
    }

    #[test]
    fn font_faces_declare_the_bundled_families() {
        let css = font_face_css();
        assert!(css.contains("font-family: \"Roboto\""));
        assert!(css.contains("font-family: \"Fraunces\""));
        assert!(css.contains("font-family: \"Inter\""));
        assert!(css.contains("font-family: \"IBM Plex Mono\""));
        assert!(css.contains("font-weight: 100 900"));
        assert_eq!(css.matches("font-family: \"IBM Plex Mono\"").count(), 2);
    }

    #[test]
    fn background_style_embeds_the_bundled_webp_as_a_data_uri() {
        let css = app_background_css();
        let prefix = ":root { --app-background-image: url(\"data:image/webp;base64,";
        let Some(encoded) = css
            .strip_prefix(prefix)
            .and_then(|rest| rest.strip_suffix("\"); }"))
        else {
            panic!("unexpected background style wrapper");
        };
        assert!(!encoded.contains("http://"));
        assert!(!encoded.contains("https://"));
        assert!(!css.contains("</style"));
        let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
            panic!("background image is not valid base64");
        };
        assert_eq!(decoded, APP_BACKGROUND_IMAGE);
    }

    #[test]
    fn bundled_background_is_a_webp_image() {
        assert!(APP_BACKGROUND_IMAGE.len() > 12);
        assert_eq!(&APP_BACKGROUND_IMAGE[..4], b"RIFF");
        assert_eq!(&APP_BACKGROUND_IMAGE[8..12], b"WEBP");
    }
}
