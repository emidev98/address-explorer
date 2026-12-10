use crate::clients::mempool::error::MempoolError;
use crate::clients::response::read_limited;
use reqwest::{Client, Response, StatusCode};
use serde::de::DeserializeOwned;
#[derive(Clone)]
pub struct HttpClient {
    client: Result<Client, String>,
    base_url: String,
    max_response_bytes: usize,
}
/// Percent-encode one path segment so stored values can never inject `?`,
/// `#`, `/`, or `..` into a third-party URL.
pub fn encode_path_segment(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push('%');
            encoded.push_str(&format!("{byte:02X}"));
        }
    }
    encoded
}

/// Validate a transaction id before it becomes a query or path segment.
pub fn encode_txid(value: &str) -> Result<String, MempoolError> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(MempoolError::InvalidPath);
    }
    Ok(encode_path_segment(value))
}

impl HttpClient {
    pub fn new(base_url: String, config: &crate::clients::mempool::config::MempoolConfig) -> Self {
        let mut builder = Client::builder();
        if let Some(headers) = &config.headers {
            builder = builder.default_headers(headers.clone());
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(timeout) = config.timeout {
            builder = builder.timeout(timeout);
        }
        let client = builder.build().map_err(|error| error.to_string());
        Self {
            client,
            base_url,
            max_response_bytes: config.max_response_bytes.max(1),
        }
    }
    fn client(&self) -> Result<&Client, MempoolError> {
        self.client
            .as_ref()
            .map_err(|error| MempoolError::Build(error.clone()))
    }
    fn url(&self, path: &str) -> String {
        let base = self.base_url.trim_end_matches('/');
        if path.starts_with('/') {
            format!("{}{}", base, path)
        } else {
            format!("{}/{}", base, path)
        }
    }
    pub async fn get_text(&self, path: &str) -> Result<String, MempoolError> {
        let response = self.client()?.get(self.url(path)).send().await?;
        let response = error_for_status(response)?;
        let bytes = read_limited(response, self.max_response_bytes).await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, MempoolError> {
        let response = self.client()?.get(self.url(path)).send().await?;
        let response = error_for_status(response)?;
        let bytes = read_limited(response, self.max_response_bytes).await?;
        Ok(serde_json::from_slice(&bytes)?)
    }
    pub async fn get_query<T: DeserializeOwned, Q>(
        &self,
        path: &str,
        query: &Q,
    ) -> Result<T, MempoolError>
    where
        Q: serde::Serialize + ?Sized,
    {
        let response = self
            .client()?
            .get(self.url(path))
            .query(query)
            .send()
            .await?;
        let response = error_for_status(response)?;
        let bytes = read_limited(response, self.max_response_bytes).await?;
        Ok(serde_json::from_slice(&bytes)?)
    }
    /// GET with repeated key/value pairs, for array parameters that
    /// `serde_urlencoded` cannot encode inside a struct.
    pub async fn get_query_pairs<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T, MempoolError> {
        let response = self
            .client()?
            .get(self.url(path))
            .query(query)
            .send()
            .await?;
        let response = error_for_status(response)?;
        let bytes = read_limited(response, self.max_response_bytes).await?;
        Ok(serde_json::from_slice(&bytes)?)
    }
    pub async fn post_text(&self, path: &str, body: String) -> Result<String, MempoolError> {
        let response = self
            .client()?
            .post(self.url(path))
            .body(body)
            .send()
            .await?;
        let response = error_for_status(response)?;
        let bytes = read_limited(response, self.max_response_bytes).await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}
/// `Response::error_for_status`, except that HTTP 429 maps to the dedicated
/// [`MempoolError::RateLimited`] so callers can pause and resume instead of
/// handling it as a generic HTTP failure.
fn error_for_status(response: Response) -> Result<Response, MempoolError> {
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        return Err(MempoolError::RateLimited);
    }
    Ok(response.error_for_status()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_segments_are_percent_encoded() {
        assert_eq!(encode_path_segment("bc1qexample"), "bc1qexample");
        assert_eq!(encode_path_segment("../address"), "..%2Faddress");
        assert_eq!(encode_path_segment("a?b#c"), "a%3Fb%23c");
        assert_eq!(encode_path_segment("a b"), "a%20b");
    }

    #[test]
    fn transaction_ids_must_be_hex_and_64_characters() {
        assert!(encode_txid("a".repeat(64).as_str()).is_ok());
        assert!(encode_txid("a".repeat(63).as_str()).is_err());
        assert!(encode_txid(&"z".repeat(64)).is_err());
        assert!(encode_txid("../../evil").is_err());
    }
}
