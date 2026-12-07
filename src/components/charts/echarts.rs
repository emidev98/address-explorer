//! Low-level Apache ECharts host for chart components.
//!
//! Chart components build their own ECharts option from their business data
//! and pass the serialized option here. Only this module talks to the ECharts
//! JavaScript API, so chart components never have to handle initialization,
//! resizing, updates, or disposal themselves.
use dioxus::prelude::*;
use std::sync::atomic::{AtomicU64, Ordering};
const ECHARTS_JS: Asset = asset!("/assets/vendor/echarts/echarts.min.js");
const ECHARTS_LICENSE: Asset = asset!("/assets/vendor/echarts/LICENSE");
const ECHARTS_D3_LICENSE: Asset = asset!("/assets/vendor/echarts/LICENSE-d3");
static NEXT_CHART_ID: AtomicU64 = AtomicU64::new(1);
fn next_chart_id() -> String {
    format!("echarts-{}", NEXT_CHART_ID.fetch_add(1, Ordering::Relaxed))
}
/// Render an ECharts option in a responsive container.
///
/// `option` must be a valid ECharts option serialized as JSON. Chart
/// components own option construction; this host only owns the ECharts
/// lifecycle.
#[component]
pub(crate) fn EChartsHost(
    option: String,
    aria_label: String,
    /// Optional explicit CSS height for charts that need more vertical room
    /// than the default `.md3-chart` height.
    #[props(default)]
    height: Option<String>,
) -> Element {
    let chart_id = use_hook(next_chart_id);
    let height_style = height
        .map(|height| format!("height: {height}; min-height: {height};"))
        .unwrap_or_default();
    use_effect(use_reactive((&option,), {
        let chart_id = chart_id.clone();
        let aria_label = aria_label.clone();
        move |(option,)| {
            document::eval(&render_script(&chart_id, &aria_label, &option));
        }
    }));
    use_drop({
        let chart_id = chart_id.clone();
        move || {
            document::eval(&dispose_script(&chart_id));
        }
    });
    rsx! {
        document::Script { src: ECHARTS_JS, defer: true }
        document::Link { rel: "license", href: ECHARTS_LICENSE }
        document::Link { rel: "license", href: ECHARTS_D3_LICENSE }
        div {
            id: "{chart_id}",
            class: "md3-chart",
            style: "{height_style}",
            role: "img",
            aria_label: "{aria_label}",
            "data-chart-label": "{aria_label}",
        }
    }
}
fn render_script(chart_id: &str, aria_label: &str, option: &str) -> String {
    let chart_id = serde_json::to_string(chart_id).unwrap_or_else(|_| "\"\"".to_string());
    let aria_label = serde_json::to_string(aria_label).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"
(() => {{
  const id = {chart_id};
  const label = {aria_label};
  const option = {option};

  if (!globalThis.__addressExplorerECharts) {{
    globalThis.__addressExplorerECharts = {{
      charts: Object.create(null),
      elements: Object.create(null),
      observers: Object.create(null),
      timers: Object.create(null),
      options: Object.create(null),
      debounces: Object.create(null),
      probe: null,
      fontProbe: null,
    }};
  }}
  const registry = globalThis.__addressExplorerECharts;

  // Hot reloads can reuse a registry created by an older host script.
  if (!registry.elements) {{
    registry.elements = Object.create(null);
  }}

  // Chart options reference app theme colors as `var(--md-sys-color-*)`
  // tokens with an optional `~alpha` suffix. Canvas fill styles cannot parse
  // CSS variables (nor the `light-dark()` the palettes use), so each token is
  // resolved through the computed `color` of a hidden probe element, which
  // always yields a canvas-ready `rgb()` value for the current palette and
  // appearance mode.
  const MD3_TOKEN = /^var\((--[\w-]+)(?:~([0-9.]+))?\)$/;

  const resolveColor = (value) => {{
    const match = MD3_TOKEN.exec(value);
    if (!match) {{
      return value;
    }}
    if (!registry.probe) {{
      const probe = document.createElement("div");
      probe.style.display = "none";
      document.body.appendChild(probe);
      registry.probe = probe;
    }}
    registry.probe.style.color = `var(${{match[1]}})`;
    const color = getComputedStyle(registry.probe).color;
    if (match[2] === undefined) {{
      return color;
    }}
    const rgb = /^rgba?\((\d+),\s*(\d+),\s*(\d+)/.exec(color);
    return rgb ? `rgba(${{rgb[1]}}, ${{rgb[2]}}, ${{rgb[3]}}, ${{match[2]}})` : color;
  }};

  const resolveThemeColors = (node) => {{
    if (typeof node === "string") {{
      return resolveColor(node);
    }}
    if (Array.isArray(node)) {{
      return node.map(resolveThemeColors);
    }}
    if (node && typeof node === "object") {{
      const resolved = {{}};
      for (const key of Object.keys(node)) {{
        resolved[key] = resolveThemeColors(node[key]);
      }}
      return resolved;
    }}
    return node;
  }};

  // Chart typography follows the same `--font-*` tokens as the document.
  // Canvas fonts do not inherit CSS, and the computed value of a custom
  // property can remain an unresolved `var()` chain, so each family token is
  // resolved through a hidden probe's computed `fontFamily`.
  const FONT_TOKEN = /^var\((--[\w-]+)\)$/;

  const resolveFontFamily = (value) => {{
    const match = FONT_TOKEN.exec(value);
    if (!match) {{
      return value;
    }}
    if (!registry.fontProbe) {{
      const probe = document.createElement("div");
      probe.style.display = "none";
      document.body.appendChild(probe);
      registry.fontProbe = probe;
    }}
    registry.fontProbe.style.fontFamily = `var(${{match[1]}})`;
    return getComputedStyle(registry.fontProbe).fontFamily || value;
  }};

  const resolveThemeFonts = (node) => {{
    if (Array.isArray(node)) {{
      return node.map(resolveThemeFonts);
    }}
    if (node && typeof node === "object") {{
      const resolved = {{}};
      for (const key of Object.keys(node)) {{
        const value = node[key];
        resolved[key] =
          key === "fontFamily" && typeof value === "string"
            ? resolveFontFamily(value)
            : resolveThemeFonts(value);
      }}
      return resolved;
    }}
    return node;
  }};

  // Chart options stay plain JSON, so a tooltip cannot embed a JavaScript
  // function directly. Instead an option may name one of these formatters;
  // the host swaps the marker for the implementation before applying it.
  const VALUE_FORMATTERS = {{
    "@two-decimals": (value) => {{
      // Line series can pass the whole data item; the close is its last
      // dimension.
      const raw = Array.isArray(value) ? value[value.length - 1] : value;
      const number = Number(raw);
      return Number.isFinite(number) ? number.toFixed(2) : String(raw);
    }},
  }};

  // Axis labels are formatted in UTC: the application stores epoch seconds
  // and every other date surface is UTC. Month ticks stay compact, while the
  // first tick after a year change gets a short wider dash above the year.
  const AXIS_MONTHS = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun",
    "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
  ];
  const AXIS_LABEL_FORMATTERS = {{
    "@date-axis-label": (() => {{
      let previousYear = null;
      return (value, index) => {{
        if (index === 0) {{
          previousYear = null;
        }}
        const numeric = Number(value);
        const date = Number.isFinite(numeric) ? new Date(numeric) : new Date(value);
        if (!Number.isFinite(date.getTime())) {{
          return String(value);
        }}
        const year = date.getUTCFullYear();
        if (previousYear !== null && previousYear !== year) {{
          previousYear = year;
          return `{{tick|}}\n{{year|${{year}}}}`;
        }}
        previousYear = year;
        return `{{day|${{date.getUTCDate()}}}} {{month|${{AXIS_MONTHS[date.getUTCMonth()]}}}}`;
      }};
    }})(),
  }};

  // Tooltip formatters are declarative markers too: the chart component puts
  // preformatted plain text on each data item, and this host swaps the marker
  // for a formatter that reads it back. No value is interpolated into source
  // code, and richText mode keeps the result plain text.
  const TOOLTIP_FORMATTERS = {{
    "@flow-tooltip": (params) => {{
      const data = params && params.data;
      if (data && typeof data.tooltipText === "string") {{
        return data.tooltipText;
      }}
      if (params && typeof params.name === "string") {{
        return typeof params.value === "undefined"
          ? params.name
          : `${{params.name}}: ${{params.value}}`;
      }}
      return params && typeof params.value !== "undefined"
        ? String(params.value)
        : "";
    }},
    "@activity-tooltip": (params) => {{
      const list = Array.isArray(params) ? params : [params];
      return list
        .map((param) => {{
          const data = param && param.data;
          if (data && typeof data.tooltipText === "string") {{
            return data.tooltipText;
          }}
          const raw = Array.isArray(data)
            ? data[data.length - 1]
            : param && param.value;
          const number = Number(raw);
          const formatted = Number.isFinite(number)
            ? number.toFixed(2)
            : String(raw);
          return `${{param.seriesName}}: ${{formatted}}`;
        }})
        .join("\\n");
    }},
  }};

  const resolveValueFormatters = (node) => {{
    if (Array.isArray(node)) {{
      return node.map(resolveValueFormatters);
    }}
    if (node && typeof node === "object") {{
      const resolved = {{}};
      for (const key of Object.keys(node)) {{
        const value = node[key];
        if (
          key === "valueFormatter" &&
          typeof value === "string" &&
          VALUE_FORMATTERS[value]
        ) {{
          resolved[key] = VALUE_FORMATTERS[value];
        }} else if (
          key === "formatter" &&
          typeof value === "string" &&
          AXIS_LABEL_FORMATTERS[value]
        ) {{
          resolved[key] = AXIS_LABEL_FORMATTERS[value];
        }} else if (
          key === "formatter" &&
          typeof value === "string" &&
          TOOLTIP_FORMATTERS[value]
        ) {{
          resolved[key] = TOOLTIP_FORMATTERS[value];
        }} else {{
          resolved[key] = resolveValueFormatters(value);
        }}
      }}
      return resolved;
    }}
    return node;
  }};

  const applyOption = (chartId) => {{
    const chart = registry.charts[chartId];
    const chartOption = registry.options[chartId];
    if (chart && chartOption) {{
      chart.setOption(
        resolveValueFormatters(
          resolveThemeColors(resolveThemeFonts(chartOption))
        ),
        true
      );
    }}
  }};

  // Palette or mode switches restyle the document through the `data-theme`
  // and `data-mode` attributes; re-resolve every chart's colors so they
  // follow.
  if (!registry.themeObserver) {{
    const reapplyTheme = () => {{
      for (const chartId of Object.keys(registry.charts)) {{
        applyOption(chartId);
      }}
    }};
    registry.themeObserver = new MutationObserver(reapplyTheme);
    registry.themeObserver.observe(document.documentElement, {{
      attributes: true,
      attributeFilter: ["data-theme", "data-mode"],
    }});
  }}

  // Bundled fonts load asynchronously. Canvas text does not automatically
  // repaint with a font that arrives after the chart was drawn, so re-apply
  // every option once the font set is ready.
  if (document.fonts && document.fonts.ready) {{
    document.fonts.ready.then(() => {{
      for (const chartId of Object.keys(registry.charts)) {{
        applyOption(chartId);
      }}
    }});
  }}

  // Keep the newest option even when the ECharts bundle is still loading.
  registry.options[id] = option;

  // Hydration keeps SSR-rendered attributes, and the server-side chart id
  // counter runs ahead of the client-side one, so the element's DOM id may
  // not match this client's id. `data-chart-label` is identical in both
  // renders and, unlike `aria-label`, is never rewritten by ECharts' own
  // accessibility output, so it anchors the fallback lookup. The element
  // found for a chart is also cached, which keeps later option updates
  // (filter changes, refreshed data) bound to the same DOM node.
  const findElement = () => {{
    const known = registry.elements[id];
    if (known && known.isConnected) {{
      return known;
    }}
    const byId = document.getElementById(id);
    if (byId && byId.getAttribute("data-chart-label") === label) {{
      return byId;
    }}
    return Array.from(document.querySelectorAll("div.md3-chart"))
      .find((candidate) => candidate.getAttribute("data-chart-label") === label) || null;
  }};

  const resize = () => {{
    const chart = registry.charts[id];
    if (chart) {{
      chart.resize();
    }}
  }};

  const apply = () => {{
    const element = findElement();
    if (!element || typeof globalThis.echarts === "undefined") {{
      return false;
    }}
    registry.elements[id] = element;

    let chart = registry.charts[id];
    if (!chart) {{
      chart = globalThis.echarts.init(element, null, {{ renderer: "canvas" }});
      registry.charts[id] = chart;

      if (typeof ResizeObserver === "function") {{
        const observer = new ResizeObserver(resize);
        observer.observe(element);
        registry.observers[id] = observer;
      }} else {{
        globalThis.addEventListener("resize", resize);
        registry.observers[id] = {{
          disconnect: () => globalThis.removeEventListener("resize", resize),
        }};
      }}
    }}

    chart.setOption(
      resolveValueFormatters(
        resolveThemeColors(resolveThemeFonts(registry.options[id]))
      ),
      true
    );
    chart.resize();
    return true;
  }};

  if (apply() || registry.timers[id]) {{
    return;
  }}

  // The script tag is inserted in the document head, so it may still be
  // loading when this effect runs.
  let attempts = 0;
  registry.timers[id] = setInterval(() => {{
    attempts += 1;
    if (apply() || attempts >= 200) {{
      clearInterval(registry.timers[id]);
      delete registry.timers[id];
    }}
  }}, 50);
}})();
"#,
    )
}
/// Zoom-capable variant of [`EChartsHost`]: identical rendering lifecycle,
/// plus a persistent eval that forwards debounced ECharts `datazoom` events
/// to Rust as `(start, end)` percentages of the current axis window. Chart
/// components use it to re-request finer data when the user narrows the
/// visible range.
#[component]
pub(crate) fn EChartsZoomHost(
    option: String,
    aria_label: String,
    on_datazoom: EventHandler<(f64, f64)>,
    /// One-shot zoom restore token: bumping it returns the visible window to
    /// the full span, even when the option itself does not change.
    reset_zoom: u64,
) -> Element {
    let chart_id = use_hook(next_chart_id);
    use_effect(use_reactive((&option,), {
        let chart_id = chart_id.clone();
        let aria_label = aria_label.clone();
        move |(option,)| {
            document::eval(&render_script(&chart_id, &aria_label, &option));
        }
    }));
    use_effect(use_reactive((&reset_zoom,), {
        let chart_id = chart_id.clone();
        move |(reset_zoom,)| {
            if reset_zoom > 0 {
                document::eval(&reset_zoom_script(&chart_id));
            }
        }
    }));
    use_effect({
        let chart_id = chart_id.clone();
        move || {
            let mut eval = document::eval(&zoom_listener_script(&chart_id));
            spawn(async move {
                while let Ok(window) = eval.recv::<(f64, f64)>().await {
                    on_datazoom.call(window);
                }
            });
        }
    });
    use_drop({
        let chart_id = chart_id.clone();
        move || {
            document::eval(&dispose_script(&chart_id));
        }
    });
    rsx! {
        document::Script { src: ECHARTS_JS, defer: true }
        document::Link { rel: "license", href: ECHARTS_LICENSE }
        document::Link { rel: "license", href: ECHARTS_D3_LICENSE }
        div {
            id: "{chart_id}",
            class: "md3-chart",
            role: "img",
            aria_label: "{aria_label}",
            "data-chart-label": "{aria_label}",
        }
    }
}
/// Subscribe to the chart's `datazoom` events and forward them, debounced, as
/// `[start, end]` percentages. The trailing never-resolving promise keeps the
/// eval task alive so its channel stays open for the lifetime of the chart.
fn zoom_listener_script(chart_id: &str) -> String {
    let chart_id = serde_json::to_string(chart_id).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"
(async () => {{
  const id = {chart_id};
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

  let chart = null;
  for (let attempts = 0; attempts < 200 && !chart; attempts += 1) {{
    const registry = globalThis.__addressExplorerECharts;
    chart = (registry && registry.charts[id]) || null;
    if (!chart) {{
      await sleep(50);
    }}
  }}
  if (!chart) {{
    return;
  }}
  const registry = globalThis.__addressExplorerECharts;

  // The debounce timer lives in the registry (not this closure) so the
  // reset-zoom script can cancel a gesture that is still pending when the
  // user asks for the full span back.
  chart.on("datazoom", (event) => {{
    const info = (event.batch && event.batch[0]) || event;
    const start = typeof info.start === "number" ? info.start : 0;
    const end = typeof info.end === "number" ? info.end : 100;
    if (registry.debounces[id]) {{
      clearTimeout(registry.debounces[id]);
    }}
    registry.debounces[id] = setTimeout(() => {{
      delete registry.debounces[id];
      dioxus.send([start, end]);
    }}, 300);
  }});

  await new Promise(() => {{}});
}})();
"#,
    )
}
/// Restore the chart's visible window to the full span, cancelling any zoom
/// gesture still sitting in the debounce timer. ECharts applies `inside` and
/// `slider` zooms client-side before the debounced event reaches Rust, so a
/// reset that arrives within the debounce would otherwise leave the chart
/// zoomed (no option changes) and the stale event would re-apply the zoom
/// right after. The `datazoom` event this action fires describes the full
/// span, which the Rust side already ignores.
fn reset_zoom_script(chart_id: &str) -> String {
    let chart_id = serde_json::to_string(chart_id).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"
(() => {{
  const registry = globalThis.__addressExplorerECharts;
  if (!registry) {{
    return;
  }}

  const id = {chart_id};

  if (registry.debounces && registry.debounces[id]) {{
    clearTimeout(registry.debounces[id]);
    delete registry.debounces[id];
  }}

  const chart = registry.charts[id];
  if (!chart) {{
    return;
  }}
  chart.dispatchAction({{ type: "dataZoom", start: 0, end: 100 }});
}})();
"#,
    )
}
fn dispose_script(chart_id: &str) -> String {
    let chart_id = serde_json::to_string(chart_id).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"
(() => {{
  const registry = globalThis.__addressExplorerECharts;
  if (!registry) {{
    return;
  }}

  const id = {chart_id};

  if (registry.timers[id]) {{
    clearInterval(registry.timers[id]);
    delete registry.timers[id];
  }}

  if (registry.debounces && registry.debounces[id]) {{
    clearTimeout(registry.debounces[id]);
    delete registry.debounces[id];
  }}

  const observer = registry.observers[id];
  if (observer) {{
    observer.disconnect();
    delete registry.observers[id];
  }}

  const chart = registry.charts[id];
  if (chart) {{
    chart.dispose();
    delete registry.charts[id];
  }}

  delete registry.elements[id];
  delete registry.options[id];
}})();
"#,
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn render_script_embeds_the_chart_id_and_option() {
        let script = render_script("echarts-7", "Test chart", r#"{"series":[]}"#);
        assert!(script.contains(r#"const id = "echarts-7";"#));
        assert!(script.contains(r#"const label = "Test chart";"#));
        assert!(script.contains(r#"const option = {"series":[]};"#));
        assert!(script.trim_start().starts_with("(() => {"));
        assert!(script.trim_end().ends_with("})();"));
    }
    #[test]
    fn render_script_anchors_the_lookup_on_the_stable_chart_label() {
        let script = render_script("echarts-7", "Test chart", "{}");
        assert!(script.contains("const findElement = () => {"));
        assert!(script.contains("candidate.getAttribute(\"data-chart-label\") === label"),);
        assert!(!script.contains("getAttribute(\"aria-label\")"));
    }
    #[test]
    fn render_script_caches_the_element_so_later_options_reach_the_chart() {
        let script = render_script("echarts-7", "Test chart", "{}");
        assert!(script.contains("const known = registry.elements[id];"));
        assert!(script.contains("registry.elements[id] = element;"));
    }
    #[test]
    fn render_script_resolves_theme_color_tokens_against_a_probe_element() {
        let script = render_script("echarts-7", "Test chart", "{}");
        assert!(script.contains("const MD3_TOKEN = /^var\\((--[\\w-]+)(?:~([0-9.]+))?\\)$/;"),);
        assert!(script.contains("const resolveThemeColors = (node) => {"));
        assert!(script.contains("probe.style.display = \"none\";"));
        assert!(script.contains("getComputedStyle(registry.probe).color"));
        assert!(script.contains("resolveThemeColors(resolveThemeFonts("));
    }
    #[test]
    fn render_script_resolves_theme_font_tokens_against_a_probe_element() {
        let script = render_script("echarts-7", "Test chart", "{}");
        assert!(script.contains("const FONT_TOKEN = /^var\\((--[\\w-]+)\\)$/;"));
        assert!(script.contains("const resolveThemeFonts = (node) => {"));
        assert!(script.contains("getComputedStyle(registry.fontProbe).fontFamily"));
        assert!(script.contains("key === \"fontFamily\""));
        assert!(script.contains("document.fonts.ready.then"));
    }
    #[test]
    fn render_script_resolves_declarative_axis_label_formatters() {
        let script = render_script("echarts-7", "Address activity", "{}");
        assert!(script.contains(r#""@date-axis-label": (() =>"#));
        assert!(script.contains("{tick|}"));
        assert!(script.contains("date.getUTCMonth()"));
        assert!(script.contains("AXIS_LABEL_FORMATTERS[value]"));
    }
    #[test]
    fn render_script_resolves_declarative_tooltip_formatters() {
        let script = render_script("echarts-7", "Funds flow", "{}");
        assert!(script.contains(r#""@flow-tooltip": (params) =>"#));
        assert!(script.contains("typeof data.tooltipText"));
        assert!(script.contains(r#"key === "formatter""#));
    }
    #[test]
    fn render_script_resolves_declarative_value_formatters() {
        let script = render_script("echarts-7", "Price trend", "{}");
        assert!(script.contains(r#""@two-decimals": (value) => {"#));
        assert!(script.contains("number.toFixed(2)"));
        assert!(script.contains("const resolveValueFormatters = (node) => {"));
        assert!(script.contains(r#"key === "valueFormatter""#));
    }
    #[test]
    fn render_script_reapplies_options_when_the_theme_changes() {
        let script = render_script("echarts-7", "Test chart", "{}");
        assert!(script.contains("new MutationObserver(reapplyTheme)"));
        assert!(script.contains("attributeFilter: [\"data-theme\", \"data-mode\"]"));
        assert!(!script.contains("prefers-color-scheme"));
    }
    #[test]
    fn dispose_script_embeds_the_chart_id() {
        let script = dispose_script("echarts-7");
        assert!(script.contains(r#"const id = "echarts-7";"#));
        assert!(script.contains("chart.dispose();"));
        assert!(script.contains("delete registry.elements[id];"));
    }
    #[test]
    fn zoom_listener_script_subscribes_and_forwards_debounced_events() {
        let script = zoom_listener_script("echarts-9");
        assert!(script.contains(r#"const id = "echarts-9";"#));
        assert!(script.contains(r#"chart.on("datazoom""#));
        assert!(script.contains("dioxus.send([start, end])"));
        assert!(script.contains("clearTimeout(registry.debounces[id])"));
        assert!(script.contains("registry.debounces[id] = setTimeout("));
        assert!(script.contains("await new Promise(() => {});"));
    }
    #[test]
    fn reset_zoom_script_cancels_pending_gestures_and_restores_the_full_span() {
        let script = reset_zoom_script("echarts-9");
        assert!(script.contains(r#"const id = "echarts-9";"#));
        assert!(script.contains("clearTimeout(registry.debounces[id])"));
        assert!(script.contains("delete registry.debounces[id]"));
        assert!(
            script.contains(r#"chart.dispatchAction({ type: "dataZoom", start: 0, end: 100 });"#,),
        );
    }
}
