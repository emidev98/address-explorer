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
    let mut x_axis_label = theme::axis_label();
    x_axis_label["formatter"] = json!("@short-date");
    x_axis_label["hideOverlap"] = json!(true);
    let mut series = vec![json!(
        { "name" : symbol, "type" : "line", "showSymbol" : false, "sampling" : "lttb",
        "lineStyle" : { "color" : theme::PRIMARY, "width" : 2, }, "itemStyle" : {
        "color" : theme::PRIMARY, }, "areaStyle" : { "color" : theme::alpha("primary",
        0.15), }, "markLine" : year_mark_line(window_start, window_end), "data" : data, }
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
    json!(
        { "animation" : false, "aria" : { "enabled" : true, }, "textStyle" :
        theme::text_style(), "grid" : { "left" : 90, "right" : 24, "top" : 24, "bottom" :
        72, }, "tooltip" : tooltip, "xAxis" : { "type" : "time", "min" : window_start *
        1000, "max" : window_end * 1000, "axisLabel" : x_axis_label, "axisLine" :
        { "lineStyle" : { "color" : theme::OUTLINE_VARIANT, }, }, }, "yAxis" : { "type" :
        "value", "scale" : true, "axisLabel" : theme::axis_label(), "splitLine" : {
        "lineStyle" : { "color" : theme::OUTLINE_VARIANT, }, }, }, "dataZoom" : [{ "type"
        : "inside", "xAxisIndex" : 0, "start" : 0, "end" : 100, }, { "type" : "slider",
        "xAxisIndex" : 0, "start" : 0, "end" : 100, "height" : 24, "borderColor" :
        "transparent", "backgroundColor" : theme::SURFACE_CONTAINER, "fillerColor" :
        theme::alpha("primary", 0.15), "handleStyle" : { "color" : theme::PRIMARY, },
        "moveHandleStyle" : { "color" : theme::PRIMARY, }, "textStyle" :
        theme::axis_label(), "dataBackground" : { "lineStyle" : { "color" :
        theme::OUTLINE_VARIANT, }, "areaStyle" : { "color" : theme::alpha("primary",
        0.2), }, }, },], "series" : series, }
    )
}
/// Year-start vertical dividers of the window, as `(year, epoch seconds)`.
///
/// The first tick is only included when the window itself starts on January
/// 1; otherwise the first divider is the next year boundary. A boundary at
/// the exact window end is outside the visible span and is skipped.
fn year_boundaries(window_start: i64, window_end: i64) -> Vec<(i64, i64)> {
    if window_end <= window_start {
        return Vec::new();
    }
    let (start_year, _, _) = civil_from_days(window_start.div_euclid(SECONDS_PER_DAY));
    let start_of_year = epoch_seconds(start_year, 1, 1, 0, 0, 0);
    let mut boundaries = Vec::new();
    if window_start == start_of_year {
        boundaries.push((start_year, window_start));
    }
    let mut year = start_year;
    loop {
        year += 1;
        let boundary = epoch_seconds(year, 1, 1, 0, 0, 0);
        if boundary >= window_end {
            break;
        }
        boundaries.push((year, boundary));
    }
    boundaries
}
/// Mark lines of the year starts: a dashed vertical divider and the year at
/// its top. The label is independent of the axis tick positions, so a year
/// change is always visible even when the ticks skip January 1.
fn year_mark_line(window_start: i64, window_end: i64) -> Value {
    let data: Vec<Value> = year_boundaries(window_start, window_end)
        .into_iter()
        .map(|(year, time)| json!({ "xAxis" : time * 1000, "name" : year.to_string(), }))
        .collect();
    json!(
        { "silent" : true, "symbol" : "none", "animation" : false, "lineStyle" : {
        "color" : theme::alpha("primary", 0.35), "type" : "dashed", "width" : 1, },
        "label" : { "show" : true, "formatter" : "{b}", "position" : "insideEndTop",
        "color" : theme::ON_SURFACE_VARIANT, "fontFamily" : theme::FONT_NUMERIC,
        "fontSize" : 11, }, "data" : data, }
    )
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
        assert_eq!(option["xAxis"]["min"], 100_000);
        assert_eq!(option["xAxis"]["max"], 900_000);
    }
    #[test]
    fn axis_labels_use_readable_dates_and_years_get_a_divider() {
        let start = epoch_seconds(2024, 1, 1, 0, 0, 0);
        let end = epoch_seconds(2025, 3, 2, 0, 0, 0);
        let option = build_option(&[point(start, 1.5)], &[], start, end, "USD");
        assert_eq!(option["xAxis"]["axisLabel"]["formatter"], "@short-date");
        assert_eq!(option["xAxis"]["axisLabel"]["hideOverlap"], true);
        let Some(marks) = option["series"][0]["markLine"]["data"].as_array() else {
            panic!("year marks");
        };
        assert_eq!(marks.len(), 2);
        assert_eq!(marks[0]["name"], "2024");
        assert_eq!(marks[0]["xAxis"], start * 1000);
        assert_eq!(marks[1]["name"], "2025");
        assert_eq!(marks[1]["xAxis"], epoch_seconds(2025, 1, 1, 0, 0, 0) * 1000,);
    }
    #[test]
    fn year_boundaries_skip_the_window_end_and_handle_an_exact_start() {
        let start = epoch_seconds(2024, 1, 1, 0, 0, 0);
        let end = epoch_seconds(2026, 1, 1, 0, 0, 0);
        assert_eq!(
            year_boundaries(start, end),
            [(2024, start), (2025, epoch_seconds(2025, 1, 1, 0, 0, 0))],
        );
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
            option["xAxis"]["axisLabel"]["color"],
            theme::ON_SURFACE_VARIANT
        );
        assert_eq!(option["tooltip"]["backgroundColor"], theme::INVERSE_SURFACE);
    }
    #[test]
    fn axis_labels_use_the_theme_numeric_font() {
        let option = build_option(&[point(100, 1.5)], &[], 100, 200, "USD");
        assert_eq!(
            option["xAxis"]["axisLabel"]["fontFamily"],
            theme::FONT_NUMERIC
        );
        assert_eq!(
            option["yAxis"]["axisLabel"]["fontFamily"],
            theme::FONT_NUMERIC
        );
    }
}
