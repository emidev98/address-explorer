//! Presentation-side helpers that apply a [`ThemePreference`] to the
//! document. The types themselves live in `domain::theme`.
use crate::domain::theme::ThemePreference;
use dioxus::prelude::*;
const FONT_ROBOTO: Asset = asset!("/assets/fonts/roboto-variable.woff2");
const FONT_FRAUNCES: Asset = asset!("/assets/fonts/fraunces-variable.woff2");
const FONT_INTER: Asset = asset!("/assets/fonts/inter-variable.woff2");
const FONT_PLEX_MONO_REGULAR: Asset = asset!("/assets/fonts/ibm-plex-mono-400.woff2");
const FONT_PLEX_MONO_MEDIUM: Asset = asset!("/assets/fonts/ibm-plex-mono-500.woff2");
pub(crate) const FONT_FACE_STYLE_ID: &str = "app-font-faces";
pub(crate) const TAILWIND_STYLE_ID: &str = "app-tailwind";
pub(crate) const MAIN_CSS_LINK_ID: &str = "app-main-css";
pub(crate) const STYLE_READINESS_TIMEOUT_MS: u32 = 10_000;
/// Render the bundled `@font-face` declarations once in the document head.
#[component]
pub fn FontFaces() -> Element {
    rsx! {
        document::Style { id: FONT_FACE_STYLE_ID, {font_face_css()} }
    }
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

/// Wait until the document head styles, default theme attributes, and bundled
/// fonts are all ready before client screens mount. The probe survives Dioxus
/// injecting head elements in effects after the first render and sends one
/// fixed outcome code to Rust.
pub(crate) fn style_readiness_script(retry: bool) -> String {
    format!(
        r#"
(async () => {{
  const fontStyleId = "{font_style_id}";
  const tailwindStyleId = "{tailwind_style_id}";
  const mainLinkId = "{main_link_id}";
  const timeoutMs = {timeout_ms};
  const retry = {retry};
  const fontSpecs = [
    '400 1em "Roboto"',
    '400 1em "Fraunces"',
    '400 1em "Inter"',
    '400 1em "IBM Plex Mono"',
    '500 1em "IBM Plex Mono"',
  ];
  let sent = false;
  let timer = 0;
  const finish = (outcome) => {{
    if (sent) return;
    sent = true;
    clearTimeout(timer);
    dioxus.send(outcome);
  }};
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const deadline = Date.now() + timeoutMs;
  timer = setTimeout(() => finish("timeout"), timeoutMs);
  const waitFor = async (check, missingCode) => {{
    while (!sent) {{
      const value = check();
      if (value) return value;
      if (Date.now() >= deadline) {{
        finish(missingCode);
        return null;
      }}
      await sleep(16);
    }}
    return null;
  }};
  try {{
    const nodes = await waitFor(() => {{
      const fontStyle = document.getElementById(fontStyleId);
      const tailwindStyle = document.getElementById(tailwindStyleId);
      const link = document.getElementById(mainLinkId);
      if (!fontStyle || !tailwindStyle || !link) return null;
      return {{ fontStyle, tailwindStyle, link }};
    }}, "head");
    if (!nodes) return;
    const themeReady = await waitFor(() => {{
      const root = document.documentElement;
      return !!(root && root.dataset.theme && root.dataset.mode);
    }}, "theme");
    if (!themeReady) return;
    let link = nodes.link;
    if (retry) {{
      if (!link.sheet) {{
        const replacement = link.cloneNode(false);
        link.parentNode.replaceChild(replacement, link);
        link = replacement;
      }}
      const oldFontStyle = document.getElementById(fontStyleId);
      if (oldFontStyle && oldFontStyle.parentNode) {{
        // A failed CSS font face stays in the error state until its rule is
        // removed; cache-busting the source makes the browser fetch it again.
        const cssText = oldFontStyle.textContent || "";
        oldFontStyle.remove();
        await sleep(16);
        if (cssText) {{
          const retryCss = cssText.replace(
            /url\((["']?)([^"')]+)\1\)/g,
            (_match, quote, source) => {{
              const separator = source.includes("?") ? "&" : "?";
              return "url(" + quote + source + separator + "retry=" + Date.now() + quote + ")";
            }}
          );
          const freshFontStyle = document.createElement("style");
          freshFontStyle.id = fontStyleId;
          freshFontStyle.textContent = retryCss;
          document.head.appendChild(freshFontStyle);
          await sleep(16);
        }}
      }}
    }}
    let linkFailed = false;
    link.addEventListener("error", () => {{ linkFailed = true; }}, {{ once: true }});
    while (!sent && !linkFailed && !link.sheet) {{
      if (Date.now() >= deadline) {{
        finish("stylesheet");
        return;
      }}
      await sleep(16);
    }}
    if (sent) return;
    if (linkFailed || !link.sheet) {{
      finish("stylesheet");
      return;
    }}
    try {{
      const loadedFontFaces = await Promise.all(
        fontSpecs.map((spec) => document.fonts.load(spec))
      );
      if (sent) return;
      if (loadedFontFaces.some((faces) => !faces || faces.length === 0)) {{
        finish("fonts");
        return;
      }}
      await document.fonts.ready;
    }} catch (_error) {{
      finish("fonts");
      return;
    }}
    if (sent) return;
    finish("ready");
  }} catch (_error) {{
    finish("head");
  }}
}})();
"#,
        font_style_id = FONT_FACE_STYLE_ID,
        tailwind_style_id = TAILWIND_STYLE_ID,
        main_link_id = MAIN_CSS_LINK_ID,
        timeout_ms = STYLE_READINESS_TIMEOUT_MS,
        retry = retry,
    )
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
    fn style_readiness_script_waits_for_head_theme_stylesheet_and_fonts() {
        let script = style_readiness_script(false);
        assert_eq!(FONT_FACE_STYLE_ID, "app-font-faces");
        assert_eq!(TAILWIND_STYLE_ID, "app-tailwind");
        assert_eq!(MAIN_CSS_LINK_ID, "app-main-css");
        assert!(script.contains("const fontStyleId = \"app-font-faces\";"));
        assert!(script.contains("const tailwindStyleId = \"app-tailwind\";"));
        assert!(script.contains("const mainLinkId = \"app-main-css\";"));
        assert!(script.contains("root.dataset.theme"));
        assert!(script.contains("root.dataset.mode"));
        assert!(script.contains("link.sheet"));
        assert!(script.contains("document.fonts.load"));
        assert!(script.contains("document.fonts.ready"));
        assert!(script.contains("'400 1em \"Roboto\"'"));
        assert!(script.contains("'400 1em \"Fraunces\"'"));
        assert!(script.contains("'400 1em \"Inter\"'"));
        assert!(script.contains("'400 1em \"IBM Plex Mono\"'"));
        assert!(script.contains("'500 1em \"IBM Plex Mono\"'"));
        assert!(script.contains("10000"));
        assert!(script.contains("dioxus.send(outcome)"));
        assert!(script.contains("finish(\"ready\")"));
        assert!(script.contains("finish(\"head\")"));
        assert!(script.contains("\"theme\""));
        assert!(script.contains("finish(\"stylesheet\")"));
        assert!(script.contains("finish(\"fonts\")"));
        assert!(script.contains("finish(\"timeout\")"));
    }

    #[test]
    fn style_readiness_retry_recreates_failed_head_resources_in_place() {
        let first = style_readiness_script(false);
        let retry = style_readiness_script(true);
        assert!(first.contains("const retry = false;"));
        assert!(retry.contains("const retry = true;"));
        assert!(first.contains("if (retry)"));
        assert!(retry.contains("link.cloneNode(false)"));
        assert!(retry.contains("parentNode.replaceChild(replacement, link)"));
        assert!(retry.contains("oldFontStyle.remove()"));
        assert!(retry.contains("oldFontStyle.textContent"));
        assert!(retry.contains("\"retry=\" + Date.now()"));
        assert!(retry.contains("createElement(\"style\")"));
        assert!(retry.contains("document.head.appendChild(freshFontStyle)"));
    }
}
