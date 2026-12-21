# UI patterns

Components, props, context, resources, shared primitives, tables, dates,
charts, currency, navigation, and accessibility. Related:
[`CONTRIBUTING.md` §3.1](../../CONTRIBUTING.md#31-currency-model-and-default-fiat-conversion),
[§5.2](../../CONTRIBUTING.md#52-components-props-and-rsx), through
[§5.14](../../CONTRIBUTING.md#514-shared-ui-primitives).

---

### PAT-UI-001 — Use the component shape

**Status:** Required
**Applies to:** `src/components/**`, `src/screens/**`
**Rule:** UI **MUST** be a `#[component]` returning `Element`, with owned props,
`#[props(default)]` for optional values, and `EventHandler<T>` callbacks.
**Why:** The shape satisfies the pinned Dioxus macro and keeps ownership clear.
**Canonical:** `src/components/modal.rs:5-15`.
**Reject when:** a borrowed prop, raw closure callback, or `Element`-returning
free function without `#[component]` is introduced.
**Verify:** `cargo check` for the affected target and `dx fmt`.
**Related:** `CONTRIBUTING.md` §5.2.
**Approved by:** `CONTRIBUTING.md` §5.2.

### PAT-UI-002 — Compose through the component facade

**Status:** Required
**Applies to:** `src/components/**`, `src/screens/**`
**Rule:** A screen or component **MUST** import shared primitives from
`crate::components::{...}`. It **MUST NOT** reach into a component submodule or
re-implement the primitive.
**Why:** One facade makes duplication visible.
**Canonical:** `src/components/mod.rs:33-75` — the surface; `src/screens/historical_prices.rs:6-11`
— a grouped import.
**Reject when:** a second scrim, checkbox, pagination bar, sort header, date
field, or chart host appears.
**Verify:** grep for the primitive class or markup; review.
**Related:** `CONTRIBUTING.md` §5.14.
**Approved by:** `CONTRIBUTING.md` §5.14.

### PAT-UI-003 — Keep a component controlled

**Status:** Required
**Applies to:** `src/components/**`
**Rule:** A reusable input **MUST** receive the committed value and emit a
validated replacement through `EventHandler`. It **MUST NOT** keep a second
independently mutable source of truth.
**Why:** The screen owns the query state; the control only reports intent.
**Canonical:** `src/components/date_picker.rs:590-619` — `value` plus
`on_change`.
**Reject when:** the component writes the persisted value or the caller and
component both keep a copy.
**Verify:** controlled-value test and review.
**Related:** `CONTRIBUTING.md` §5.4, §5.13.
**Approved by:** `CONTRIBUTING.md` §5.13.

### PAT-UI-004 — Put every dialog in `Modal`

**Status:** Required
**Applies to:** `src/components/**`, `src/screens/**`
**Rule:** A modal dialog **MUST** use the shared `Modal` shell with `title` or
`aria_label`, `title_id`, and `on_close`. The shell owns the scrim, Escape, roles,
and propagation stop.
**Why:** One shell keeps focus, dismissal, and ARIA consistent.
**Canonical:** `src/components/modal.rs:21-51`; caller `src/components/edit_price_dialog.rs:52-56`.
**Reject when:** `md3-dialog-scrim` or a hand-rolled close header appears.
**Verify:** keyboard Escape, scrim click, and focus-return review.
**Related:** `CONTRIBUTING.md` §5.14.
**Approved by:** `CONTRIBUTING.md` §5.14.

### PAT-UI-005 — Confirm destruction with `ConfirmDialog`

**Status:** Required
**Applies to:** `src/components/**`, `src/screens/**`
**Rule:** A destructive action **MUST** use `ConfirmDialog` unless the
`confirm_destructive_actions` setting skips it for an empty cascade.
**Why:** The confirmation copy and focus behavior stay uniform.
**Canonical:** `src/components/confirm_dialog.rs:19-41`.
**Reject when:** a custom confirm modal or a bare button deletes directly.
**Verify:** destructive-path test and manual check.
**Related:** `CONTRIBUTING.md` §5.12, §5.14.
**Approved by:** `CONTRIBUTING.md` §5.14.

### PAT-UI-006 — Build tables from the shared state and controls

**Status:** Required
**Applies to:** `src/screens/**`
**Rule:** A table **MUST** use `use_table_state`, `SortableHeader`, optional
`use_table_selection` with `TableSelectionHeader` and `TableSelectionCell`, the
shared `use_table_page_size(TableId)` hook, and `TablePagination`. Each table
persists its page size (10, 25, 50, 100, or 500; default 10) in root-loaded
`InterfaceSettings`; changing page size **MUST** reset the page to 0 and
preserve selection. Selection **MUST** persist across table page changes and be
included in bulk actions even when selected on another page. Sort or filter
changes **MUST** reset the page and clear selection; successful bulk actions
clear it. Header bulk actions **MUST** target the explicit selection when
non-empty and otherwise every row matching the current table filters/scope,
resolved server-side; batch targets are not capped at 100 ids.
**Why:** The shared state keeps pagination, sorting, and bulk actions consistent.
**Canonical:** `src/screens/historical_prices.rs:88-98,328-488`.
**Reject when:** a local pagination bar, sort header, select-all checkbox, or
page-size constant appears.
**Verify:** table interaction test and review.
**Related:** `CONTRIBUTING.md` §5.11.
**Approved by:** `CONTRIBUTING.md` §5.11.

### PAT-UI-007 — Use `DatePicker` for dates

**Status:** Required
**Applies to:** `src/screens/**`, `src/components/**`
**Rule:** A date or date-range field **MUST** use `DatePicker`, with
`DateSelection`, bounded by the stored span where one exists.
**Why:** Parsing, presets, bounds, and accessibility stay in one component.
**Canonical:** `src/components/date_picker.rs:590-619`; screen use `src/screens/historical_prices.rs:228-241`.
**Reject when:** a native `<input type="date">` or hand-built calendar appears.
**Verify:** keyboard, bounds, and preset review.
**Related:** `CONTRIBUTING.md` §5.13.
**Approved by:** `CONTRIBUTING.md` §5.13.

### PAT-UI-008 — Give each chart its own component

**Status:** Required
**Applies to:** `src/components/charts/**`
**Rule:** Every chart **MUST** be a dedicated component that owns the complete
option and presentation. A screen **MUST NOT** build an ECharts option.
**Why:** Chart internals stay out of the page and can be tested in isolation.
**Canonical:** `src/components/charts/price_trend_chart.rs:27-49`.
**Reject when:** a screen imports `serde_json` to shape a chart option or calls
ECharts.
**Verify:** review props and `build_option` test.
**Related:** `CONTRIBUTING.md` §5.10.
**Approved by:** `CONTRIBUTING.md` §5.10.

### PAT-UI-009 — Pass domain data and use the host tokens

**Status:** Required
**Applies to:** `src/components/charts/**`
**Rule:** A chart **MUST** receive domain data and presentation metadata only,
render through `EChartsHost`/`EChartsZoomHost`, and use `charts::theme` tokens.
It **MUST NOT** expose a raw option to the screen.
**Why:** The host owns lifecycle and token resolution; the palette stays live.
**Canonical:** `src/components/charts/echarts.rs:21-59`;
`src/components/charts/theme.rs:13-66`.
**Reject when:** a hardcoded color or direct JavaScript call appears.
**Verify:** light/dark render and resize review.
**Related:** `CONTRIBUTING.md` §5.10.
**Approved by:** `CONTRIBUTING.md` §5.10.

### PAT-UI-010 — Provide shared context once at the root

**Status:** Required
**Applies to:** `src/app.rs`, `src/components/**`
**Rule:** App-wide context **MUST** be provided once by the root and read through
a `use_*` accessor. A screen **MUST NOT** refetch the same setting or keep a
second mutable copy. Persisted per-table page sizes live in `InterfaceSettings`
and are read through `use_table_page_size(TableId)`.
**Why:** One provider keeps every surface synchronized.
**Canonical:** `src/app.rs:324` — fiat provider; `src/components/fiat_currency.rs:22-23`
— accessor.
**Reject when:** a second provider or independent setting fetch appears.
**Verify:** change the setting and confirm every open surface updates.
**Related:** `CONTRIBUTING.md` §5.4, §3.1.
**Approved by:** `CONTRIBUTING.md` §5.4.

### PAT-UI-011 — Render explicit async states

**Status:** Required
**Applies to:** `src/screens/**`, `src/components/**`
**Rule:** A resource-backed surface **MUST** distinguish loading, success,
empty, and failure. Failure **MUST** show an actionable message; it **MUST NOT**
render an empty success.
**Why:** A blank table is indistinguishable from a load failure.
**Canonical:** `src/screens/historical_prices.rs:290-304`.
**Reject when:** `None`, `Err`, and empty all render the same text.
**Verify:** review each match arm and the failure path.
**Related:** `CONTRIBUTING.md` §5.6, §9.
**Approved by:** `CONTRIBUTING.md` §5.6.

### PAT-UI-012 — Restart the resource after a write

**Status:** Required
**Applies to:** `src/screens/**`
**Rule:** After a successful write, the screen **MUST** restart the affected
resource or reload the record so the visible state comes from the backend.
**Why:** A local signal is not proof of a committed write.
**Canonical:** `src/screens/historical_prices.rs:505-507,565-567`.
**Reject when:** only a signal updates and the table keeps stale rows.
**Verify:** write then confirm the row changes without a manual reload.
**Related:** `CONTRIBUTING.md` §5.5.
**Approved by:** `CONTRIBUTING.md` §5.5.

### PAT-UI-013 — Optimistically update and revert on failure

**Status:** Variant
**Applies to:** `src/components/**`, `src/screens/**`
**Use when:** a preference toggle should feel immediate and the previous value is
cheap to restore.
**Do not use when:** the write can partially succeed or the value is a durable
record.
**Rule:** Apply the new value, disable the control while saving, and restore the
previous value with an error toast on failure.
**Why:** The UI stays responsive without hiding a failed save.
**Canonical:** `src/components/app_shell.rs:42-75`.
**Reject when:** the optimistic value stays after failure.
**Verify:** failed-save test and review.
**Related:** `CONTRIBUTING.md` §5.5.
**Approved by:** `CONTRIBUTING.md` §5.5.

### PAT-UI-014 — Declare navigation once

**Status:** Required
**Applies to:** `src/navigation.rs`, `src/app.rs`
**Rule:** A screen **MUST** add one `Destination` with label, icon, and the
primary/settings group, plus its route in the `Route` enum. The page header
**MUST** use the same label.
**Why:** Every shell presentation stays in sync.
**Canonical:** `src/navigation.rs:18-26`; routes `src/app.rs:21-46`.
**Reject when:** a route exists without a destination or the label differs.
**Verify:** every shell width and the page header.
**Related:** `CONTRIBUTING.md` §5.3, §5.14.
**Approved by:** `CONTRIBUTING.md` §5.14.

### PAT-UI-015 — Give every control an accessible contract

**Status:** Required
**Applies to:** `src/components/**`, `src/screens/**`
**Rule:** An icon-only control **MUST** have `aria_label` (and usually `title`);
a toggle **MUST** expose `aria_pressed`; a dialog **MUST** expose its role and
label; a status **MUST** use the matching live region.
**Why:** The UI remains usable without sight or a pointer.
**Canonical:** `src/components/table_controls.rs:163-164`;
`src/components/modal.rs:35-40`; `src/components/sync_prices_dialog.rs:195-201`.
**Reject when:** an unlabeled icon button, unlabeled checkbox, or silent status
is introduced.
**Verify:** keyboard and screen-reader review.
**Related:** `CONTRIBUTING.md` §5.3, §5.13.
**Approved by:** `CONTRIBUTING.md` §5.13.

### PAT-UI-016 — Use the split-pane editor for persistent editing

**Status:** Variant
**Applies to:** `src/components/exchanges/inspector.rs`
**Use when:** an editor stays open beside the table and switching rows is the
primary workflow.
**Do not use when:** the task is a one-shot create or confirm.
**Rule:** The pane **MUST** be a `section.md3-card`, own its dirty state and
close action, and keep the table visible.
**Why:** A modal would cover the context being edited.
**Canonical:** `src/components/exchanges/inspector.rs:152-179`.
**Reject when:** a persistent editor is forced into a modal or loses its close
control.
**Verify:** row switching and dirty-state review.
**Related:** `CONTRIBUTING.md` §5.17.
**Approved by:** `CONTRIBUTING.md` §5.17.

### PAT-UI-017 — Use raw UTC datetime text only for time of day

**Status:** Variant
**Applies to:** `src/components/exchanges/inspector.rs`
**Use when:** the workflow needs a date and a time and no shared datetime control
exists.
**Do not use when:** the value is date-only.
**Rule:** The field **MUST** label UTC, use the `YYYY-MM-DD HH:mm` placeholder,
and validate at the service boundary.
**Why:** `DatePicker` intentionally covers dates only.
**Canonical:** `src/components/exchanges/inspector.rs:219-228`.
**Reject when:** a date-only field uses the raw input.
**Verify:** invalid and boundary datetime test.
**Related:** `CONTRIBUTING.md` §5.13.
**Approved by:** `CONTRIBUTING.md` §5.13.

### PAT-UI-018 — Keep the empty table row

**Status:** Required
**Applies to:** `src/screens/**`
**Rule:** An empty table **MUST** keep its header and render one row spanning all
columns with a page-specific explanation. It **MUST NOT** replace the whole table
with a loose paragraph.
**Why:** The column contract stays visible and the empty state has a place.
**Canonical:** `src/screens/addresses.rs:370-377`.
**Reject when:** the empty branch drops the table or the explanation is generic.
**Verify:** empty-state review at narrow and wide widths.
**Related:** `CONTRIBUTING.md` §5.11.
**Approved by:** `CONTRIBUTING.md` §5.11.

### PAT-UI-019 — Bundle a theme-aware application backdrop

**Status:** Required
**Applies to:** `assets/backgrounds/**`, `src/components/theme.rs`,
`styles/tailwind.css`
**Rule:** A full-window decorative application backdrop **MUST** be a committed
asset under `assets/backgrounds/` with photographer, source, license, and
derivative provenance in the adjacent README. Its bytes **MUST** be embedded
with `include_bytes!` and injected as a base64 `data:` URI from a
`document::Style` component mounted in `DocumentHead`. It **MUST** paint through
fixed, `pointer-events: none`, negative-z `::before` pseudo-elements on `#main`
and `#screens`, with the stacking context isolated on `#main` and none on
`#screens`, and **MUST NOT** animate or transition. CSS **MUST** define
background filter and fade tokens for every `ThemePalette` × `ThemeMode` pair;
adding a palette **MUST** add both light and dark blocks. The backdrop **MUST
NOT** use `asset!`-served files or remote URLs.
**Why:** One shape keeps the image offline, binary-embedded, theme-aware, and
behind all app content without trapping modal z-indexes or filtering UI text.
**Canonical:** `src/components/theme.rs:13-33` —
`APP_BACKGROUND_IMAGE`/`AppBackgroundStyle`; `styles/tailwind.css:417-521` —
background tokens and fixed pseudo-element layers.
**Reject when:** a remote/hotlinked image, `asset!` file fetch as the only
backdrop, `filter` applied to a content-bearing element, a stacking context on
`#screens`, missing palette/mode tokens, or animation applied to the backdrop.
**Verify:** tests assert the injected `data:` URI has no remote URL and iterate
every `ThemePalette::ALL` × `ThemeMode::ALL` token selector; manual light/dark
palette, animation, and offline reload checks.
**Related:** `CONTRIBUTING.md` §5.3, §5.14; `docs/ARCHITECTURE.md` bundled theme
backdrop section.
**Approved by:** #227.

## Known deviations

| Path:line | Competing shape | Canonical replacement | Follow-up |
| --- | --- | --- | --- |
| None. | | | |

`ThemePaletteSelect` stays local to the settings screen: it has one consumer,
and the swatch listbox has no second shape to share yet. `TableState::sort`
already resets the page, so the evidence handlers need no extra call.
