use crate::clients::frankfurter::error::FrankfurterError;
use crate::clients::frankfurter::http::HttpClient;
use crate::clients::frankfurter::types::Coverage;
use serde::Serialize;
/// Endpoints for `/coverage`.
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
pub struct CoverageEndpoints {
    http: HttpClient,
}
impl CoverageEndpoints {
    pub fn new(http: HttpClient) -> Self {
        Self { http }
    }
    /// Returns the first and last eligible observation dates at which
    /// `/rates` with the same base, quotes and providers returns at least one
    /// record. Defaults to the EUR-based daily blended feed.
    ///
    /// Null bounds mean no queryable pair. Interior gaps are possible, and
    /// bounds are request dates, not necessarily returned record dates.
    pub async fn get_coverage(
        &self,
        base: Option<&str>,
        quotes: &[&str],
        providers: &[&str],
    ) -> Result<Coverage, FrankfurterError> {
        #[derive(Serialize)]
        struct Query<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            base: Option<&'a str>,
            #[serde(
                skip_serializing_if = "slice_is_empty",
                serialize_with = "join_comma_slice"
            )]
            quotes: &'a [&'a str],
            #[serde(
                skip_serializing_if = "slice_is_empty",
                serialize_with = "join_comma_slice"
            )]
            providers: &'a [&'a str],
        }
        let query = Query {
            base,
            quotes,
            providers,
        };
        self.http.get_query("/coverage", &query).await
    }
}
