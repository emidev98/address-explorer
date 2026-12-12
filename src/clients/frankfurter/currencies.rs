use crate::clients::frankfurter::error::FrankfurterError;
use crate::clients::mempool::http::encode_path_segment;

use crate::clients::frankfurter::http::HttpClient;
use crate::clients::frankfurter::rates::join_comma_strings;
use crate::clients::frankfurter::types::{Currency, CurrencyDetail};
use serde::Serialize;
/// Optional scope for the currency catalogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurrencyScope {
    /// Include legacy currencies that no longer have publication coverage.
    All,
}
impl CurrencyScope {
    pub fn as_param(&self) -> &'static str {
        match self {
            Self::All => "all",
        }
    }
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
pub struct Currencies {
    http: HttpClient,
}
impl Currencies {
    pub fn new(http: HttpClient) -> Self {
        Self { http }
    }
    /// Returns available currencies with their names and publication date
    /// ranges. Without providers, the catalogue covers eligible daily sources
    /// plus pegged currencies; [CurrencyScope::All] also includes legacy
    /// currencies.
    ///
    /// These dates do not guarantee a queryable base/quote pair; use
    /// `/coverage` (see [CoverageEndpoints]) with matching query filters.
    pub async fn get_currencies(
        &self,
        scope: Option<CurrencyScope>,
        providers: &[&str],
    ) -> Result<Vec<Currency>, FrankfurterError> {
        #[derive(Serialize)]
        struct Query<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            scope: Option<&'a str>,
            #[serde(
                skip_serializing_if = "slice_is_empty",
                serialize_with = "join_comma_slice"
            )]
            providers: &'a [&'a str],
        }
        let query = Query {
            scope: scope.map(|scope| scope.as_param()),
            providers,
        };
        self.http.get_query("/currencies", &query).await
    }
    /// Returns details for a single currency, including provider information
    /// or peg metadata.
    pub async fn get_currency(&self, code: &str) -> Result<CurrencyDetail, FrankfurterError> {
        let code = encode_path_segment(code);
        self.http.get(&format!("/currency/{code}")).await
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scope_maps_to_the_api_value() {
        assert_eq!(CurrencyScope::All.as_param(), "all");
    }
}
