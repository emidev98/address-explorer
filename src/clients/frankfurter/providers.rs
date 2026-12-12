use crate::clients::frankfurter::error::FrankfurterError;
use crate::clients::mempool::http::encode_path_segment;

use crate::clients::frankfurter::http::HttpClient;
use crate::clients::frankfurter::rates::{join_comma_strings, Expand, Group};
use crate::clients::frankfurter::types::{Provider, Rate};
use serde::Serialize;
/// Optional filters for [`Providers::get_provider_rates`]. Fields left at
/// their default are omitted from the request.
///
/// Identical to the parameters of `/rates` except `providers`: the path
/// already scopes rates to one provider. Without a date parameter the latest
/// provider rates are returned.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ProviderRatesQuery {
    /// Single date (YYYY-MM-DD) to query.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// Start of a date range (YYYY-MM-DD).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// End of a date range (YYYY-MM-DD); defaults to today.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Base currency code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Quote currency codes to include, e.g. `["USD", "GBP"]`.
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "join_comma_strings"
    )]
    pub quotes: Vec<String>,
    /// Downsample a date range by week or month.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<Group>,
    /// Optional fields to expand per rate record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expand: Option<Expand>,
}
impl ProviderRatesQuery {
    #[cfg(test)]
    pub(crate) fn to_params(&self) -> Result<String, serde_urlencoded::ser::Error> {
        serde_urlencoded::to_string(self)
    }
}
#[derive(Serialize)]
struct ProviderRateQuery<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    date: Option<&'a str>,
}
#[derive(Clone)]
pub struct Providers {
    http: HttpClient,
}
impl Providers {
    pub fn new(http: HttpClient) -> Self {
        Self { http }
    }
    /// Returns available exchange rate data providers with their publication
    /// coverage.
    pub async fn get_providers(&self) -> Result<Vec<Provider>, FrankfurterError> {
        self.http.get("/providers").await
    }
    /// Returns one entry from `/providers`, by key (case-insensitive).
    pub async fn get_provider(&self, provider: &str) -> Result<Provider, FrankfurterError> {
        let provider = encode_path_segment(provider);
        self.http.get(&format!("/providers/{provider}")).await
    }
    /// Returns one provider's rates as published, unblended. Identical to
    /// `/rates?providers={provider}`: same parameters, same records, same
    /// limits. Native-base records carry the provider's published digits;
    /// other bases are derived.
    pub async fn get_provider_rates(
        &self,
        provider: &str,
        query: ProviderRatesQuery,
    ) -> Result<Vec<Rate>, FrankfurterError> {
        let provider = encode_path_segment(provider);
        let path = format!("/providers/{provider}/rates");
        self.http.get_query(&path, &query).await
    }
    /// Returns one provider's rate for a single currency pair. Identical to
    /// `/rate/{base}/{quote}?providers={provider}`. The pair may be published
    /// directly or derived from the provider's own rates for both currencies.
    pub async fn get_provider_rate(
        &self,
        provider: &str,
        base: &str,
        quote: &str,
        date: Option<&str>,
    ) -> Result<Rate, FrankfurterError> {
        let provider = encode_path_segment(provider);
        let base = encode_path_segment(base);
        let quote = encode_path_segment(quote);
        let path = format!("/providers/{provider}/rate/{base}/{quote}");
        self.http
            .get_query(&path, &ProviderRateQuery { date })
            .await
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::clients::frankfurter::rates::Group;
    #[test]
    fn default_query_sends_no_params() {
        let query = ProviderRatesQuery::default();
        assert_eq!(query.to_params().unwrap(), ""); // allow-unwrap: test setup.
    }
    #[test]
    fn fields_map_to_their_query_names_in_order() {
        let query = ProviderRatesQuery {
            date: Some("2024-05-15".into()),
            from: Some("2024-01-01".into()),
            to: Some("2024-01-31".into()),
            base: Some("EUR".into()),
            quotes: vec!["USD".into()],
            group: Some(Group::Week),
            expand: Some(Expand::Providers),
        };
        assert_eq!(
            query.to_params().unwrap(), // allow-unwrap: test setup.
            "date=2024-05-15&from=2024-01-01&to=2024-01-31&base=EUR&quotes=USD&group=week&expand=providers"
        );
    }
}
