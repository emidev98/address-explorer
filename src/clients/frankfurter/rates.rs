use crate::clients::frankfurter::error::FrankfurterError;
use crate::clients::mempool::http::encode_path_segment;

use crate::clients::frankfurter::http::HttpClient;
use crate::clients::frankfurter::types::Rate;
use serde::Serialize;
/// Downsample a date range by time period.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    /// One record per ISO week.
    Week,
    /// One record per calendar month.
    Month,
}
impl Group {
    pub fn as_param(&self) -> &'static str {
        match self {
            Self::Week => "week",
            Self::Month => "month",
        }
    }
}
/// Optional fields to expand per rate record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Expand {
    /// Adds a per-provider rate breakdown to each record.
    Providers,
}
impl Expand {
    pub fn as_param(&self) -> &'static str {
        match self {
            Self::Providers => "providers",
        }
    }
}
/// Optional filters for the `/rates` query. Fields left at their default are
/// omitted from the request.
///
/// `date` cannot be combined with `from`/`to`; the server rejects such
/// combinations with HTTP 422. Without any date parameter the latest rates
/// are returned.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RatesQuery {
    /// Single date (YYYY-MM-DD) to query.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// Start of a date range (YYYY-MM-DD).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// End of a date range (YYYY-MM-DD); defaults to today.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Base currency code; defaults to EUR.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Quote currency codes to include, e.g. `["USD", "GBP"]`.
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "join_comma_strings"
    )]
    pub quotes: Vec<String>,
    /// Provider keys to blend, e.g. `["ECB", "TCMB"]`.
    ///
    /// Requests naming providers recompute the blend per date, so at daily
    /// granularity they return HTTP 422 for ranges longer than five years: a
    /// single provider is exempt and serves any range.
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "join_comma_strings"
    )]
    pub providers: Vec<String>,
    /// Downsample a date range by week or month.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<Group>,
    /// Optional fields to expand per rate record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expand: Option<Expand>,
}
impl RatesQuery {
    #[cfg(test)]
    pub(crate) fn to_params(&self) -> Result<String, serde_urlencoded::ser::Error> {
        serde_urlencoded::to_string(self)
    }
}
/// Join string values as one comma-delimited query value.
pub(crate) fn join_comma_strings<S>(values: &[String], serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(&values.join(","))
}
#[derive(Serialize)]
struct RateQuery<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    date: Option<&'a str>,
    #[serde(
        skip_serializing_if = "slice_is_empty",
        serialize_with = "join_comma_slice"
    )]
    providers: &'a [&'a str],
}
fn slice_is_empty<T>(values: &[T]) -> bool {
    values.is_empty()
}
fn join_comma_slice<S>(values: &[&str], serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_str(&values.join(","))
}
#[derive(Clone)]
pub struct Rates {
    http: HttpClient,
}
impl Rates {
    pub fn new(http: HttpClient) -> Self {
        Self { http }
    }
    /// Returns exchange rates blended across providers, as an array of
    /// [Rate] records where each record is a single currency pair. Without
    /// date parameters in `query` the latest rates are returned.
    ///
    /// Ranges longer than five years return HTTP 422 when recompute-per-date
    /// features are requested (see [RatesQuery::providers] and
    /// [Expand::Providers]); aggregate with [Group], narrow with quotes, or
    /// split the range into shorter requests in that case.
    pub async fn get_rates(&self, query: RatesQuery) -> Result<Vec<Rate>, FrankfurterError> {
        self.http.get_query("/rates", &query).await
    }
    /// Returns the blended exchange rate for a single currency pair. Without
    /// `date`, returns the latest rate. A same-currency pair returns the
    /// identity rate of 1.
    pub async fn get_rate(
        &self,
        base: &str,
        quote: &str,
        date: Option<&str>,
        providers: &[&str],
    ) -> Result<Rate, FrankfurterError> {
        let base = encode_path_segment(base);
        let quote = encode_path_segment(quote);
        let path = format!("/rate/{base}/{quote}");
        let query = RateQuery { date, providers };
        self.http.get_query(&path, &query).await
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_query_sends_no_params() {
        let query = RatesQuery::default();
        assert_eq!(query.to_params().unwrap(), ""); // allow-unwrap: test setup.
    }
    #[test]
    fn dates_map_to_their_query_names() {
        let query = RatesQuery {
            date: Some("2024-01-15".into()),
            from: Some("2024-01-01".into()),
            to: Some("2024-01-31".into()),
            ..Default::default()
        };
        assert_eq!(
            query.to_params().unwrap(), // allow-unwrap: test setup.
            "date=2024-01-15&from=2024-01-01&to=2024-01-31"
        );
    }
    #[test]
    fn filters_and_enums_map_to_api_values() {
        let query = RatesQuery {
            base: Some("USD".into()),
            quotes: vec!["GBP".into(), "JPY".into()],
            providers: vec!["ECB".into(), "TCMB".into()],
            group: Some(Group::Month),
            expand: Some(Expand::Providers),
            ..Default::default()
        };
        assert_eq!(
            query.to_params().unwrap(), // allow-unwrap: test setup.
            "base=USD&quotes=GBP%2CJPY&providers=ECB%2CTCMB&group=month&expand=providers"
        );
    }
    #[test]
    fn group_and_expand_use_lowercase_params() {
        assert_eq!(Group::Week.as_param(), "week");
        assert_eq!(Group::Month.as_param(), "month");
        assert_eq!(Expand::Providers.as_param(), "providers");
    }
}
