//! Directional page transitions for destination changes inside `#screens`.
use crate::app::Route;
use crate::navigation::{Destination, PageTransition};
use dioxus::prelude::*;

const PAGE_TRANSITION_KEYS: [&str; 4] = [
    "scale-up-scale-up",
    "scale-down-scale-down",
    "scale-down-from-bottom",
    "scale-down-from-top",
];

// Registered in App before Router mounts so popstate still sees the old page.
const PAGE_TRANSITION_SETUP_SCRIPT: &str = r##"
(() => {
  if (typeof document === "undefined" || typeof window === "undefined" || typeof globalThis === "undefined") return;
  if (globalThis.__addressExplorerPageTransitions) return;
  let pendingSnapshot = null, cleanupTimer = null, animationCleanup = null, generation = 0;
  const removeExitLayers = () => document.querySelectorAll(".md3-page-exit-layer").forEach((layer) => layer.remove());
  const clearVisuals = () => {
    if (cleanupTimer !== null) { clearTimeout(cleanupTimer); cleanupTimer = null; }
    if (animationCleanup) { animationCleanup(); animationCleanup = null; }
    removeExitLayers();
    const screens = document.getElementById("screens");
    if (screens) screens.removeAttribute("data-page-transition");
  };
  const snapshotLiveLayer = () => {
    const live = document.querySelector(".md3-screen-live");
    const clone = live && live.cloneNode(true);
    if (!clone || !clone.classList) return;
    clone.classList.remove("md3-screen-live");
    clone.classList.add("md3-screen-snapshot");
    const copyPair = (selector, copy) => {
      const sources = live.querySelectorAll(selector), targets = clone.querySelectorAll(selector);
      for (let i = 0; i < Math.min(sources.length, targets.length); i += 1) { try { copy(sources[i], targets[i]); } catch (_error) {} }
    };
    copyPair("canvas", (source, target) => {
      target.width = source.width; target.height = source.height;
      const context = target.getContext("2d");
      if (context) context.drawImage(source, 0, 0);
    });
    copyPair("input, textarea, select", (source, target) => {
      if (source.tagName !== target.tagName) return;
      if (source.tagName === "SELECT") {
        for (let i = 0; i < source.options.length; i += 1) if (source.options[i] && target.options[i]) target.options[i].selected = source.options[i].selected;
      } else {
        target.value = source.value;
        if (typeof source.checked === "boolean") target.checked = source.checked;
        if (typeof source.selected === "boolean") target.selected = source.selected;
      }
    });
    clone.querySelectorAll("[id]").forEach((node) => node.removeAttribute("id"));
    if (clone.hasAttribute("id")) clone.removeAttribute("id");
    pendingSnapshot = clone;
  };
  document.addEventListener("click", (event) => {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const raw = event.target, element = raw && raw.nodeType === 1 ? raw : raw && raw.parentElement;
    const anchor = element && typeof element.closest === "function" ? element.closest("a[href]") : null;
    if (!anchor || anchor.hasAttribute("target") || anchor.hasAttribute("download")) return;
    let url = null;
    try { url = new URL(anchor.href, window.location.href); } catch (_error) { return; }
    if (url && url.origin === window.location.origin && url.pathname !== window.location.pathname) snapshotLiveLayer();
  }, { capture: true });
  window.addEventListener("popstate", snapshotLiveLayer, { capture: true });
  const cancel = () => { pendingSnapshot = null; generation += 1; clearVisuals(); };
  const start = (kind) => {
    const pending = pendingSnapshot;
    pendingSnapshot = null;
    clearVisuals();
    if (typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    generation += 1;
    const token = generation, screens = document.getElementById("screens"), stage = document.querySelector(".md3-screen-stage");
    if (!screens || !stage) return;
    if (pending) {
      const layer = document.createElement("div");
      layer.className = "md3-page-exit-layer";
      layer.setAttribute("aria-hidden", "true");
      layer.setAttribute("inert", "");
      layer.appendChild(pending);
      stage.appendChild(layer);
    }
    void stage.offsetWidth; // Observe the cleared attribute so repeated kinds restart.
    screens.dataset.pageTransition = kind;
    let completed = 0;
    const expected = pending ? 2 : 1;
    const finish = () => { if (token === generation) clearVisuals(); };
    const onEnd = (event) => {
      if (token !== generation || !event.animationName || !event.animationName.startsWith("md3-page-")) return;
      completed += 1;
      if (completed >= expected) finish();
    };
    stage.addEventListener("animationend", onEnd, true);
    animationCleanup = () => stage.removeEventListener("animationend", onEnd, true);
    cleanupTimer = setTimeout(finish, 1100);
  };
  globalThis.__addressExplorerPageTransitions = { capture: snapshotLiveLayer, start, cancel };
})();
"##;

const PAGE_TRANSITION_CANCEL_SCRIPT: &str = r##"(() => {
  const bridge = globalThis.__addressExplorerPageTransitions;
  if (bridge && typeof bridge.cancel === "function") bridge.cancel();
})();"##;

fn start_page_transition_script(kind: &str) -> String {
    if !PAGE_TRANSITION_KEYS.contains(&kind) {
        return PAGE_TRANSITION_CANCEL_SCRIPT.to_string();
    }
    format!(
        r##"(() => {{
  const bridge = globalThis.__addressExplorerPageTransitions;
  if (bridge && typeof bridge.start === "function") bridge.start("{kind}");
}})();"##
    )
}

/// Install the pre-router snapshot listeners once before the router mounts.
pub fn use_page_transition_listener() {
    use_hook(|| document::eval(PAGE_TRANSITION_SETUP_SCRIPT));
}

/// Outlet wrapper that animates resolved destination changes inside `#screens`.
#[component]
pub fn PageTransitionLayer() -> Element {
    let current_route = use_route::<Route>();
    let mut previous_destination = use_signal(|| Destination::from_route(&current_route));
    use_effect(use_reactive((&current_route,), move |(route,)| {
        let next = Destination::from_route(&route);
        let transition = match (previous_destination(), next) {
            (Some(from), Some(to)) => PageTransition::between(from, to),
            _ => None,
        };
        previous_destination.set(next);
        if let Some(kind) = transition {
            document::eval(&start_page_transition_script(kind.css_key()));
        } else {
            document::eval(PAGE_TRANSITION_CANCEL_SCRIPT);
        }
    }));
    rsx! {
        div { class: "md3-screen-stage",
            div { class: "md3-screen-live", Outlet::<Route> {} }
        }
    }
}

#[cfg(test)]
#[rustfmt::skip]
mod tests {
    use super::*;
    #[test]
    fn setup_script_registers_capture_snapshot_and_safety_guards() {
        let s = PAGE_TRANSITION_SETUP_SCRIPT;
        assert!(s.contains("__addressExplorerPageTransitions") && s.contains("\"click\"") && s.contains("\"popstate\""));
        assert!(s.contains("capture: true") && s.contains("cloneNode(true)") && s.contains("md3-screen-snapshot"));
        assert!(s.contains("drawImage") && s.contains("input, textarea, select") && s.contains("removeAttribute(\"id\")"));
        assert!(s.contains("inert") && s.contains("aria-hidden") && s.contains("md3-page-exit-layer"));
        assert!(s.contains("prefers-reduced-motion: reduce") && s.contains("1100"));
        assert!(!s.contains("preventDefault") && !s.contains("stopPropagation"));
    }
    #[test]
    fn start_script_accepts_only_fixed_manifest_keys() {
        for key in PAGE_TRANSITION_KEYS {
            assert!(start_page_transition_script(key).contains(&format!("bridge.start(\"{key}\")")));
        }
        for rejected in ["/funds-flow", "Settings", "\"); alert(1); //"] {
            let script = start_page_transition_script(rejected);
            assert_eq!(script, PAGE_TRANSITION_CANCEL_SCRIPT);
            assert!(!script.contains(rejected));
        }
    }
    #[test]
    fn cancel_script_clears_bridge_state() {
        let script = PAGE_TRANSITION_CANCEL_SCRIPT;
        assert!(script.contains("bridge.cancel()") && !script.contains("bridge.start"));
    }
}
