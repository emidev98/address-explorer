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

const PAGE_TRANSITION_FALLBACK_SCRIPT: &str = r##"(() => { dioxus.send("instant"); })();"##;

// Registered in App before Router mounts so popstate interrupts native routing.
const PAGE_TRANSITION_SETUP_TEMPLATE: &str = r##"
(() => {
  if (typeof document === "undefined" || typeof window === "undefined" || typeof globalThis === "undefined") return Promise.resolve();
  const paths = __PATHS__, transitions = __TRANSITIONS__, bridge = globalThis.__addressExplorerPageTransitions || {};
  bridge.dioxus = dioxus; globalThis.__addressExplorerPageTransitions = bridge;
  if (bridge.installed) return new Promise(() => {});
  bridge.installed = true; bridge.generation = 0;
  bridge.destination = () => document.getElementById("screens")?.dataset.destination || "";
  bridge.destinationForPath = (pathname) => Object.entries(paths).find(([path]) => path === pathname || (path !== "/" && pathname.startsWith(`${path}/`)))?.[1] || "";
  bridge.supported = () => typeof document.startViewTransition === "function" && !window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
  bridge.setOrigin = () => {
    const rect = document.getElementById("screens")?.getBoundingClientRect(); if (!rect) return;
    const x = (Math.max(rect.left, 0) + Math.min(rect.right, window.innerWidth)) / 2, y = (Math.max(rect.top, 0) + Math.min(rect.bottom, window.innerHeight)) / 2;
    document.documentElement.style.setProperty("--md3-page-origin-x", `${x}px`); document.documentElement.style.setProperty("--md3-page-origin-y", `${y}px`);
  };
  bridge.cleanup = (token) => {
    if (token !== bridge.generation) return;
    delete document.documentElement.dataset.pageTransition;
    document.documentElement.style.removeProperty("--md3-page-origin-x"); document.documentElement.style.removeProperty("--md3-page-origin-y");
  };
  bridge.prepare = (kind) => !bridge.supported() ? false : (bridge.oldDestination = bridge.destination(), bridge.setOrigin(), document.documentElement.dataset.pageTransition = kind, true);
  bridge.waitForDestination = (expected, token, timeout = 600) => new Promise((resolve) => {
    const start = performance.now();
    const check = () => {
      if (token !== bridge.generation) return resolve(false);
      const current = bridge.destination(), matched = expected ? current === expected : current !== bridge.oldDestination;
      return matched || performance.now() - start >= timeout ? resolve(matched) : requestAnimationFrame(check);
    };
    requestAnimationFrame(check);
  });
  bridge.startClick = (kind, dioxus) => {
    let sent = false; const send = (message) => { if (!sent) { sent = true; dioxus.send(message); } };
    if (!bridge.prepare(kind)) return send("instant");
    const token = ++bridge.generation, timer = setTimeout(() => { if (!sent) { bridge.cleanup(token); bridge.generation += 1; send("instant"); } }, 250);
    try {
      const transition = document.startViewTransition(async () => {
        if (token !== bridge.generation) return send("stale");
        send("update"); await bridge.waitForDestination(null, token); clearTimeout(timer);
      });
      transition.finished.catch(() => {}).finally(() => { clearTimeout(timer); bridge.cleanup(token); });
    } catch (_error) { clearTimeout(timer); bridge.cleanup(token); send("instant"); }
  };
  window.addEventListener("popstate", (event) => {
    if (!bridge.supported()) return;
    const oldKey = bridge.destination(), newKey = bridge.destinationForPath(window.location.pathname);
    const kind = newKey && oldKey && transitions[oldKey] ? transitions[oldKey][newKey] : null;
    if (!kind) return;
    event.stopImmediatePropagation();
    const path = window.location.pathname + window.location.search + window.location.hash, savedState = event.state;
    if (!bridge.prepare(kind)) return bridge.dioxus.send(path);
    const token = ++bridge.generation; let restored = false;
    const restore = () => {
      if (restored || token !== bridge.generation) return; restored = true;
      window.history.replaceState(savedState, "", window.location.href);
      if (Array.isArray(savedState) && savedState.length >= 2) window.scrollTo(savedState[0], savedState[1]);
    };
    try {
      const transition = document.startViewTransition(async () => {
        if (token !== bridge.generation) return;
        bridge.dioxus.send(path);
        const arrived = await bridge.waitForDestination(newKey, token);
        if (token !== bridge.generation) return;
        if (!arrived) return window.location.reload();
        restore();
      });
      transition.finished.catch(() => {}).finally(() => { if (token === bridge.generation) restore(); bridge.cleanup(token); });
    } catch (_error) { bridge.cleanup(token); bridge.dioxus.send(path); window.setTimeout(restore, 150); }
  }, true);
  return new Promise(() => {});
})();
"##;

#[rustfmt::skip]
fn json_string(value: &str) -> String { serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string()) }

#[rustfmt::skip]
fn menu_destinations() -> impl Iterator<Item = Destination> { Destination::PRIMARY.into_iter().chain(Destination::SETTINGS) }

#[rustfmt::skip]
fn page_transition_setup_script() -> String {
    let paths = menu_destinations().map(|d| format!("{}:{}", json_string(&d.route().to_string()), json_string(d.label()))).collect::<Vec<_>>().join(",");
    let transitions = menu_destinations().map(|from| format!("{}:{{{}}}", json_string(from.label()), menu_destinations().filter_map(|to| PageTransition::between(from, to).map(|t| format!("{}:{}", json_string(to.label()), json_string(t.css_key())))).collect::<Vec<_>>().join(","))).collect::<Vec<_>>().join(",");
    PAGE_TRANSITION_SETUP_TEMPLATE.replace("__PATHS__", &format!("{{{paths}}}")).replace("__TRANSITIONS__", &format!("{{{transitions}}}"))
}

#[rustfmt::skip]
fn start_click_transition_script(kind: &str) -> String {
    if !PAGE_TRANSITION_KEYS.contains(&kind) { return PAGE_TRANSITION_FALLBACK_SCRIPT.to_string(); }
    format!(r##"(() => {{ const bridge = globalThis.__addressExplorerPageTransitions; if (!bridge || typeof bridge.startClick !== "function") {{ dioxus.send("instant"); return; }} bridge.startClick("{kind}", dioxus); }})();"##)
}

#[derive(Clone, Copy)]
#[rustfmt::skip]
struct PageTransitionController { generation: Signal<u64>, pending_popstate: Signal<Option<(u64, String)>> }

/// Install the pre-router View Transition bridge and popstate listener once.
#[rustfmt::skip]
pub fn use_page_transition_listener() {
    let mut generation = use_signal(|| 0u64); let mut pending_popstate = use_signal(|| None::<(u64, String)>);
    use_context_provider(|| PageTransitionController { generation, pending_popstate });
    let mut eval = use_hook(|| document::eval(&page_transition_setup_script()));
    use_future(move || async move {
        while let Ok(path) = eval.recv::<String>().await {
            let next = (generation)() + 1; generation.set(next); pending_popstate.set(Some((next, path)));
        }
    });
}

/// Menu anchor that runs a View Transition before pushing its destination.
#[rustfmt::skip]
#[component]
pub fn PageLink(
    to: Route,
    #[props(default)] class: Option<String>, #[props(default)] aria_label: Option<String>,
    #[props(default)] title: Option<String>, #[props(default)] aria_current: Option<String>,
    #[props(default)] role: Option<String>, #[props(default)] onclick: EventHandler<MouseEvent>,
    children: Element,
) -> Element {
    let navigator = use_navigator();
    let current = use_route::<Route>();
    let controller = use_context::<PageTransitionController>();
    let mut generation = controller.generation;
    let href = to.to_string();
    let route = to.clone();
    rsx! {
        a {
            href: "{href}", class, aria_label, title, aria_current, role,
            onclick: move |event: MouseEvent| {
                if !event.modifiers().is_empty() || event.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary) { return; }
                event.prevent_default(); let next_generation = generation() + 1; generation.set(next_generation);
                let transition = Destination::from_route(&current).zip(Destination::from_route(&route)).and_then(|(from, to)| PageTransition::between(from, to));
                if let Some(kind) = transition {
                    let script = start_click_transition_script(kind.css_key()); let route = route.clone();
                    spawn(async move {
                        let mut eval = document::eval(&script);
                        if let Ok(message) = eval.recv::<String>().await { if matches!(message.as_str(), "update" | "instant") && generation() == next_generation { navigator.push(route); } }
                    });
                } else { navigator.push(route.clone()); }
                onclick.call(event);
            },
            {children}
        }
    }
}

/// Resolves popstate navigation requests and keeps the outlet in place.
#[rustfmt::skip]
#[component]
pub fn PageTransitionLayer() -> Element {
    let navigator = use_navigator(); let controller = use_context::<PageTransitionController>();
    let mut pending_popstate = controller.pending_popstate; let generation = controller.generation;
    use_effect(move || {
        let Some((request_generation, path)) = pending_popstate() else { return; };
        pending_popstate.set(None); if generation() != request_generation { return; }
        if let Ok(route) = path.parse::<Route>() { navigator.replace(route); }
    });
    rsx! { Outlet::<Route> {} }
}

#[cfg(test)]
#[rustfmt::skip]
mod tests {
    use super::*;
    #[test]
    fn setup_script_is_derived_from_the_manifest() {
        let script = page_transition_setup_script();
        for needle in ["globalThis.__addressExplorerPageTransitions = bridge", "startViewTransition", "stopImmediatePropagation", "prefers-reduced-motion: reduce", "/funds-flow", "Funds Flow", "Historical Prices", "scale-up-scale-up", "scale-down-scale-down", "scale-down-from-bottom", "scale-down-from-top"] {
            assert!(script.contains(needle), "setup script missing {needle}");
        }
        assert!(!script.contains("__PATHS__") && !script.contains("__TRANSITIONS__") && !script.contains("cloneNode") && !script.contains("drawImage"));
    }
    #[test]
    fn click_script_accepts_only_fixed_manifest_keys() {
        for key in PAGE_TRANSITION_KEYS { assert!(start_click_transition_script(key).contains(&format!("bridge.startClick(\"{key}\", dioxus)"))); }
        for rejected in ["/funds-flow", "Settings", "\"); alert(1); //"] {
            let script = start_click_transition_script(rejected);
            assert_eq!(script, PAGE_TRANSITION_FALLBACK_SCRIPT); assert!(!script.contains(rejected));
        }
        assert!(PAGE_TRANSITION_FALLBACK_SCRIPT.contains("dioxus.send(\"instant\")"));
    }
}
