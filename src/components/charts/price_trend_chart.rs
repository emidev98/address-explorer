//! Price trend chart: the BTC close price of one fiat symbol over time,
//! rendered with Apache ECharts as a zoomable line chart.
//!
//! The screen supplies a downsampled window of the stored history; the chart
//! owns every presentation detail, including the `inside` and `slider`
//! dataZoom controls. When the user narrows the visible range the chart
//! reports the new window through `on_zoom` so the screen can re-request
//! finer data; loading, empty, and error states stay with the screen.
use super::echarts::EChartsZoomHost;
use super::theme;
use crate::components::format::{format_address, format_btc};
use crate::domain::address::{AddressActivityDetail, AddressActivityPoint};
use crate::domain::civil_time::{civil_from_days, epoch_seconds, format_datetime, SECONDS_PER_DAY};
use crate::domain::price::Price;
use dioxus::prelude::*;
use serde_json::{json, Value};
/// Render the historical price trend as a zoomable line chart.
///
/// `points` are the bucketed closes of `[window_start, window_end]` (epoch
/// seconds, oldest first); the axis spans exactly that window so zoom
/// percentages map linearly onto it. `on_zoom` receives the `(start, end)`
/// percentages the user narrowed the window to.
///
/// Optional `markers` add one scatter point per on-chain transaction or
/// exchange purchase at the nearest stored close. The line stays the only
/// series when they are empty.
#[component]
pub fn PriceTrendChart(
    points: Vec<Price>,
    #[props(default)] markers: Vec<AddressActivityPoint>,
    window_start: i64,
    window_end: i64,
    symbol: String,
    on_zoom: EventHandler<(f64, f64)>,
    /// One-shot zoom restore token: bumping it returns the visible window to
    /// the full span even when the option itself does not change.
    reset_zoom: u64,
    #[props(default = "Price trend".to_string())] aria_label: String,
) -> Element {
    let option = build_option(&points, &markers, window_start, window_end, &symbol).to_string();
    rsx! {
        EChartsZoomHost {
            option,
            aria_label,
            on_datazoom: on_zoom,
            reset_zoom,
        }
    }
}
/// Build the complete ECharts option for the supplied window of closes.
fn build_option(
    points: &[Price],
    markers: &[AddressActivityPoint],
    window_start: i64,
    window_end: i64,
    symbol: &str,
) -> Value {
    let data: Vec<Value> = points
        .iter()
        .map(|price| json!([price.close_time * 1000, price.close]))
        .collect();
    let mut tooltip = theme::tooltip("axis");
    tooltip["formatter"] = json!("@activity-tooltip");
    tooltip["renderMode"] = json!("richText");
    tooltip["valueFormatter"] = json!(theme::TOOLTIP_TWO_DECIMALS);
    let mut series = vec![json!(
        { "name" : symbol, "type" : "line", "showSymbol" : false, "sampling" : "lttb",
        "lineStyle" : { "color" : theme::PRIMARY, "width" : 2, }, "itemStyle" : {
        "color" : theme::PRIMARY, }, "areaStyle" : { "color" : theme::alpha("primary",
        0.15), }, "data" : data, }
    )];
    let onchain = marker_series(
        "On-chain transaction",
        "circle",
        theme::SECONDARY_CONTAINER,
        theme::ON_SECONDARY_CONTAINER,
        points,
        markers
            .iter()
            .filter(|point| matches!(point.detail, AddressActivityDetail::OnChain { .. })),
    );
    if onchain["data"]
        .as_array()
        .is_some_and(|data| !data.is_empty())
    {
        series.push(onchain);
    }
    let purchases = marker_series(
        "Exchange purchase",
        "diamond",
        theme::TERTIARY_CONTAINER,
        theme::ON_TERTIARY_CONTAINER,
        points,
        markers
            .iter()
            .filter(|point| matches!(point.detail, AddressActivityDetail::ExchangePurchase { .. })),
    );
    if purchases["data"]
        .as_array()
        .is_some_and(|data| !data.is_empty())
    {
        series.push(purchases);
    }
    let mut date_labels = theme::axis_label();
    date_labels["formatter"] = json!("{d} {MMM}");
    date_labels["showMinLabel"] = json!(true);
    date_labels["showMaxLabel"] = json!(true);
    date_labels["hideOverlap"] = json!(true);
    let mut year_labels = theme::axis_label();
    year_labels["formatter"] = json!("{yyyy}");
    year_labels["margin"] = json!(20);
    year_labels["fontWeight"] = json!("bold");
    year_labels["color"] = json!(theme::ON_SURFACE);
    let year_starts = year_boundaries(window_start, window_end);
    let segments = year_segments(window_start, window_end);
    let year_moments = year_moments(&segments);
    let slider_years = year_overlay(&segments, &year_moments, window_start, window_end);
    year_labels["customValues"] = json!(year_moments
        .iter()
        .map(|(_, time)| time * 1000)
        .collect::<Vec<_>>());
    let x_axes = json!([
        { "type" : "time", "min" : window_start * 1000, "max" : window_end * 1000,
        "axisLabel" : date_labels, "axisLine" : { "lineStyle" : { "color" :
        theme::OUTLINE_VARIANT, }, }, },
        { "type" : "time", "min" : window_start * 1000, "max" : window_end * 1000,
        "position" : "bottom", "axisLine" : { "show" : false, }, "splitLine" : { "show" :
        false, }, "axisPointer" : { "show" : false, }, "axisTick" : { "show" : true,
        "customValues" : year_starts, "length" : 10, "lineStyle" : { "color" :
        theme::ON_SURFACE_VARIANT, "width" : 2, }, }, "axisLabel" : year_labels, },
    ]);
    json!(
        { "animation" : false, "aria" : { "enabled" : true, }, "textStyle" :
        theme::text_style(), "grid" : { "left" : 90, "right" : 24, "top" : 24, "bottom" :
        104, }, "graphic" : slider_years, "tooltip" : tooltip, "xAxis" : x_axes,
        "yAxis" : { "type" : "value", "scale" : true, "axisLabel" : theme::axis_label(),
        "splitLine" : { "lineStyle" : { "color" : theme::OUTLINE_VARIANT, }, }, },
        "dataZoom" : [{ "type" : "inside", "xAxisIndex" : [0, 1], "start" : 0, "end" :
        100, }, { "type" : "slider", "xAxisIndex" : [0, 1], "left" : 8, "right" : 8,
        "start" : 0, "end" : 100, "height" : 24, "showDetail" : false,
        "borderColor" : "transparent", "backgroundColor" : theme::SURFACE_CONTAINER,
        "fillerColor" : theme::alpha("primary", 0.15), "handleStyle" : { "color" :
        theme::PRIMARY, }, "moveHandleStyle" : { "color" : theme::PRIMARY, }, "textStyle"
        : theme::axis_label(), "dataBackground" : { "lineStyle" : { "color" :
        theme::OUTLINE_VARIANT, }, "areaStyle" : { "color" : theme::alpha("primary",
        0.2), }, }, },], "series" : series, }
    )
}
/// Year dividers and labels over the slider track.
///
/// A label sits at the middle of each visible year, not at the boundary, so the
/// years spread across the track instead of piling up at one edge. Spans wider
/// than sixteen years thin the labels while keeping every divider. The overlay
/// is silent, leaving all pointer and drag interaction to the slider beneath.
fn year_overlay(
    segments: &[(i64, i64, i64)],
    moments: &[(i64, i64)],
    window_start: i64,
    window_end: i64,
) -> Vec<Value> {
    if window_end <= window_start {
        return Vec::new();
    }
    let span = (window_end - window_start).max(1) as f64;
    let position = |time: i64| format!("{:.4}%", (time - window_start) as f64 / span * 100.0);
    let mut graphic = Vec::new();
    for (year, _, _) in segments {
        let boundary = epoch_seconds(*year, 1, 1, 0, 0, 0);
        if boundary > window_start && boundary < window_end {
            graphic.push(json!(
                { "type" : "line", "left" : position(boundary), "bottom" : 0,
                "silent" : true, "shape" : { "x1" : 0, "y1" : 0, "x2" : 0, "y2" : 24, },
                "style" : { "stroke" : theme::OUTLINE_VARIANT, "lineWidth" : 1, }, }
            ));
        }
    }
    for (year, time) in moments {
        graphic.push(json!(
            { "type" : "text", "left" : position(*time), "bottom" : 2, "silent" : true,
            "style" : { "text" : year.to_string(), "fill" : theme::ON_SURFACE_VARIANT,
            "fontFamily" : theme::FONT_NUMERIC, "fontSize" : 11, "align" : "center", }, }
        ));
    }
    graphic
}
/// Visible calendar-year segments as `(year, first second, last second)`.
fn year_segments(window_start: i64, window_end: i64) -> Vec<(i64, i64, i64)> {
    if window_end < window_start {
        return Vec::new();
    }
    let first_year = civil_from_days(window_start.div_euclid(SECONDS_PER_DAY)).0;
    let last_year = civil_from_days(window_end.div_euclid(SECONDS_PER_DAY)).0;
    let mut segments = Vec::new();
    for year in first_year..=last_year {
        let year_start = epoch_seconds(year, 1, 1, 0, 0, 0).max(window_start);
        let year_end = epoch_seconds(year + 1, 1, 1, 0, 0, 0)
            .saturating_sub(1)
            .min(window_end);
        if year_start <= year_end {
            segments.push((year, year_start, year_end));
        }
    }
    segments
}
/// One midpoint per displayed year. Wider spans keep at most sixteen labels.
fn year_moments(segments: &[(i64, i64, i64)]) -> Vec<(i64, i64)> {
    let stride = segments.len().div_ceil(16).max(1);
    segments
        .iter()
        .enumerate()
        .filter(|(index, _)| index % stride == 0)
        .map(|(_, (year, start, end))| (*year, (start + end) / 2))
        .collect()
}
/// Epoch-millisecond values of every UTC new year inside the visible window.
///
/// The second X axis uses them as explicit ticks: a two-pixel-wide mark stays
/// inside the axis band instead of drawing a full-height grid line.
fn year_boundaries(window_start: i64, window_end: i64) -> Vec<i64> {
    if window_end < window_start {
        return Vec::new();
    }
    let first_year = civil_from_days(window_start.div_euclid(SECONDS_PER_DAY)).0;
    let last_year = civil_from_days(window_end.div_euclid(SECONDS_PER_DAY)).0;
    (first_year..=last_year)
        .map(|year| epoch_seconds(year, 1, 1, 0, 0, 0))
        .filter(|start| *start >= window_start && *start <= window_end)
        .map(|start| start * 1000)
        .collect()
}
/// Build one scatter series for markers of a single kind.
///
/// Markers without any price point in the window are dropped because the
/// chart has no Y value to place them at. Every remaining marker uses the
/// closest close to its timestamp.
fn marker_series<'a>(
    name: &'static str,
    symbol: &'static str,
    fill: &'static str,
    border: &'static str,
    points: &[Price],
    markers: impl Iterator<Item = &'a AddressActivityPoint>,
) -> Value {
    let data: Vec<Value> = markers
        .filter_map(|marker| {
            let price = points
                .iter()
                .min_by_key(|price| price.close_time.abs_diff(marker.time))?
                .close;
            Some(json!(
                { "name" : marker_name(marker), "value" : [marker.time * 1000, price],
                "tooltipText" : marker_tooltip(marker), }
            ))
        })
        .collect();
    json!(
        { "name" : name, "type" : "scatter", "symbol" : symbol, "symbolSize" : 8,
        "itemStyle" : { "color" : fill, "borderColor" : border, "borderWidth" : 1, },
        "data" : data, }
    )
}
/// Display label of one marker: the address description, shortened address,
/// or provider name.
fn marker_name(marker: &AddressActivityPoint) -> String {
    match &marker.detail {
        AddressActivityDetail::OnChain {
            address,
            description,
        } => description
            .clone()
            .unwrap_or_else(|| format_address(address)),
        AddressActivityDetail::ExchangePurchase { provider, .. } => provider.clone(),
    }
}
/// Tooltip body of one marker. Exchange purchases name their BTC amount; both
/// kinds carry their UTC timestamp.
fn marker_tooltip(marker: &AddressActivityPoint) -> String {
    let time = format_datetime(marker.time);
    match &marker.detail {
        AddressActivityDetail::OnChain {
            address,
            description,
        } => match description {
            Some(description) => {
                format!("{description}\nOn-chain transaction\n{time} UTC\n{address}")
            }
            None => format!(
                "{}\nOn-chain transaction\n{time} UTC",
                format_address(address)
            ),
        },
        AddressActivityDetail::ExchangePurchase {
            provider,
            amount_sats,
        } => format!(
            "{provider}\nExchange purchase\n{} · {time} UTC",
            format_btc(*amount_sats)
        ),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn point(close_time: i64, close: f64) -> Price {
        Price {
            symbol: "USD".to_string(),
            close_time,
            close,
        }
    }
    #[test]
    fn data_points_are_epoch_milliseconds_pairs_oldest_first() {
        let option = build_option(&[point(100, 1.5), point(200, 2.5)], &[], 100, 200, "USD");
        let data = option["series"][0]["data"].as_array().expect("series data");
        assert_eq!(data, &[json!([100_000, 1.5]), json!([200_000, 2.5])]);
        assert_eq!(option["series"][0]["name"], "USD");
    }
    #[test]
    fn axis_spans_the_requested_window_so_zoom_maps_linearly() {
        let option = build_option(&[point(100, 1.5)], &[], 100, 900, "EUR");
        assert_eq!(option["xAxis"][0]["min"], 100_000);
        assert_eq!(option["xAxis"][0]["max"], 900_000);
    }
    #[test]
    fn x_axis_uses_day_and_month_labels_with_visible_edges() {
        let option = build_option(&[point(100, 1.5)], &[], 100, 900, "USD");
        assert_eq!(option["xAxis"][0]["axisLabel"]["formatter"], "{d} {MMM}");
        assert_eq!(option["xAxis"][0]["axisLabel"]["showMinLabel"], true);
        assert_eq!(option["xAxis"][0]["axisLabel"]["showMaxLabel"], true);
    }
    #[test]
    fn year_boundaries_get_a_wider_axis_only_tick_and_year_label() {
        let start = epoch_seconds(2023, 11, 1, 0, 0, 0);
        let end = epoch_seconds(2025, 2, 1, 0, 0, 0);
        let option = build_option(&[point(start, 1.5)], &[], start, end, "USD");
        let year_axis = &option["xAxis"][1];
        assert_eq!(year_axis["axisLabel"]["formatter"], "{yyyy}");
        assert_eq!(year_axis["axisTick"]["lineStyle"]["width"], 2);
        assert_eq!(year_axis["splitLine"]["show"], false);
        assert_eq!(
            year_axis["axisTick"]["customValues"],
            json!([
                epoch_seconds(2024, 1, 1, 0, 0, 0) * 1000,
                epoch_seconds(2025, 1, 1, 0, 0, 0) * 1000,
            ]),
        );
        let Some(year_labels) = year_axis["axisLabel"]["customValues"].as_array() else {
            panic!("year labels");
        };
        assert_eq!(year_labels.len(), 3);
        assert_ne!(
            year_axis["axisLabel"]["customValues"],
            year_axis["axisTick"]["customValues"],
        );
        let Some(graphic) = option["graphic"].as_array() else {
            panic!("graphic");
        };
        assert_eq!(graphic.len(), 5);
        let labels: Vec<&Value> = graphic
            .iter()
            .filter(|entry| entry["type"] == "text")
            .collect();
        assert_eq!(labels.len(), 3);
        assert_eq!(labels[0]["style"]["text"], "2023");
        assert_eq!(labels[1]["style"]["text"], "2024");
        assert_eq!(labels[2]["style"]["text"], "2025");
        assert_ne!(labels[0]["left"], labels[1]["left"]);
        assert_ne!(labels[1]["left"], labels[2]["left"]);
        assert_eq!(option["dataZoom"][1]["left"], 8);
        assert_eq!(option["dataZoom"][1]["right"], 8);
    }
    #[test]
    fn zoom_controls_cover_inside_and_slider_at_full_span() {
        let option = build_option(&[], &[], 0, 100, "USD");
        let data_zoom = option["dataZoom"].as_array().expect("dataZoom");
        assert_eq!(data_zoom.len(), 2);
        for entry in data_zoom {
            assert_eq!(entry["start"], 0);
            assert_eq!(entry["end"], 100);
        }
        assert_eq!(data_zoom[0]["type"], "inside");
        assert_eq!(data_zoom[1]["type"], "slider");
        assert_eq!(data_zoom[1]["showDetail"], false);
        assert!(data_zoom[1].get("handleLabel").is_none());
    }
    #[test]
    fn tooltip_uses_the_activity_formatter_in_rich_text() {
        let option = build_option(&[point(100, 1.5)], &[], 100, 200, "USD");
        assert_eq!(option["tooltip"]["formatter"], "@activity-tooltip");
        assert_eq!(option["tooltip"]["renderMode"], "richText");
    }
    fn onchain(time: i64, address: &str, description: Option<&str>) -> AddressActivityPoint {
        AddressActivityPoint {
            time,
            detail: AddressActivityDetail::OnChain {
                address: address.to_string(),
                description: description.map(str::to_string),
            },
        }
    }
    fn purchase(time: i64, provider: &str, amount_sats: i64) -> AddressActivityPoint {
        AddressActivityPoint {
            time,
            detail: AddressActivityDetail::ExchangePurchase {
                provider: provider.to_string(),
                amount_sats,
            },
        }
    }
    #[test]
    fn no_markers_leave_only_the_price_line() {
        let option = build_option(&[point(100, 1.5)], &[], 100, 200, "USD");
        assert_eq!(option["series"].as_array().map_or(0, Vec::len), 1);
        assert_eq!(option["series"][0]["type"], "line");
    }
    #[test]
    fn marker_kinds_become_separate_scatter_series_at_the_nearest_close() {
        let points = [point(100, 1.5), point(200, 2.5)];
        let markers = [
            onchain(
                140,
                "bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq",
                Some("Savings"),
            ),
            purchase(260, "Binance", 10_000),
        ];
        let option = build_option(&points, &markers, 100, 300, "USD");
        let Some(series) = option["series"].as_array() else {
            panic!("series");
        };
        assert_eq!(series.len(), 3);
        assert_eq!(series[1]["name"], "On-chain transaction");
        assert_eq!(series[1]["data"][0]["value"], json!([140_000, 1.5]));
        assert_eq!(series[1]["data"][0]["name"], "Savings");
        assert_eq!(series[2]["name"], "Exchange purchase");
        assert_eq!(series[2]["data"][0]["value"], json!([260_000, 2.5]));
        assert!(series[2]["data"][0]["tooltipText"]
            .as_str()
            .is_some_and(|text| text.contains("Exchange purchase")));
        assert!(series[2]["data"][0]["tooltipText"]
            .as_str()
            .is_some_and(|text| text.contains("0.0001 ₿")));
    }
    #[test]
    fn colors_are_theme_tokens_the_host_resolves() {
        let option = build_option(&[point(100, 1.5)], &[], 100, 200, "USD");
        assert_eq!(option["series"][0]["lineStyle"]["color"], theme::PRIMARY);
        assert_eq!(
            option["series"][0]["areaStyle"]["color"],
            theme::alpha("primary", 0.15),
        );
        assert_eq!(
            option["xAxis"][0]["axisLabel"]["color"],
            theme::ON_SURFACE_VARIANT
        );
        assert_eq!(option["tooltip"]["backgroundColor"], theme::INVERSE_SURFACE);
    }
    #[test]
    fn axis_labels_use_the_theme_numeric_font() {
        let option = build_option(&[point(100, 1.5)], &[], 100, 200, "USD");
        assert_eq!(
            option["xAxis"][0]["axisLabel"]["fontFamily"],
            theme::FONT_NUMERIC
        );
        assert_eq!(
            option["yAxis"]["axisLabel"]["fontFamily"],
            theme::FONT_NUMERIC
        );
    }
}
