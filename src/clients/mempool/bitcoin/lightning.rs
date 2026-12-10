use crate::clients::mempool::bitcoin::types::{Channel, NetworkStats, Node, NodeStats};
use crate::clients::mempool::error::MempoolError;
use crate::clients::mempool::http::{encode_path_segment, HttpClient};
use serde::Serialize;
#[derive(Serialize)]
struct ChannelsQuery<'a> {
    public_key: &'a str,
    status: &'a str,
    index: i64,
}
#[derive(Clone)]
pub struct Lightning {
    http: HttpClient,
}
impl Lightning {
    pub fn new(http: HttpClient) -> Self {
        Self { http }
    }
    pub async fn get_network_stats(&self) -> Result<NetworkStats, MempoolError> {
        self.http.get("/v1/lightning/statistics/latest").await
    }
    pub async fn get_nodes_in_country(&self, country: &str) -> Result<Vec<Node>, MempoolError> {
        let value = encode_path_segment(country);
        self.http
            .get(&format!("/v1/lightning/nodes/country/{value}"))
            .await
    }
    pub async fn get_nodes_stats_per_country(&self) -> Result<serde_json::Value, MempoolError> {
        self.http.get("/v1/lightning/nodes/countries").await
    }
    pub async fn get_nodes_hosted_by_isp(&self, isp: i64) -> Result<Vec<Node>, MempoolError> {
        self.http
            .get(&format!("/v1/lightning/nodes/isp/{}", isp))
            .await
    }
    pub async fn get_isp_ranking(&self) -> Result<serde_json::Value, MempoolError> {
        self.http.get("/v1/lightning/nodes/isp-ranking").await
    }
    pub async fn get_liquidity_ranking(&self) -> Result<Vec<Node>, MempoolError> {
        self.http
            .get("/v1/lightning/nodes/rankings/liquidity")
            .await
    }
    pub async fn get_connectivity_ranking(&self) -> Result<Vec<Node>, MempoolError> {
        self.http
            .get("/v1/lightning/nodes/rankings/connectivity")
            .await
    }
    pub async fn get_oldest_nodes(&self) -> Result<Vec<Node>, MempoolError> {
        self.http.get("/v1/lightning/nodes/rankings/age").await
    }
    pub async fn get_node_stats(&self, public_key: &str) -> Result<Node, MempoolError> {
        let value = encode_path_segment(public_key);
        self.http.get(&format!("/v1/lightning/nodes/{value}")).await
    }
    pub async fn get_historical_node_stats(
        &self,
        public_key: &str,
    ) -> Result<Vec<NodeStats>, MempoolError> {
        let public_key = encode_path_segment(public_key);
        self.http
            .get(&format!("/v1/lightning/nodes/{public_key}/statistics"))
            .await
    }
    pub async fn get_channel(&self, id: &str) -> Result<Channel, MempoolError> {
        let value = encode_path_segment(id);
        self.http
            .get(&format!("/v1/lightning/channels/{value}"))
            .await
    }
    pub async fn get_channels_from_txids(
        &self,
        tx_ids: &[String],
    ) -> Result<Vec<serde_json::Value>, MempoolError> {
        let query = tx_ids
            .iter()
            .map(|id| ("txId[]", id.clone()))
            .collect::<Vec<_>>();
        self.http
            .get_query_pairs("/v1/lightning/channels/txids", &query)
            .await
    }
    pub async fn get_channels_from_node_public_key(
        &self,
        public_key: &str,
        status: &str,
        index: Option<i64>,
    ) -> Result<Vec<Channel>, MempoolError> {
        let idx = index.unwrap_or(0);
        let query = ChannelsQuery {
            public_key,
            status,
            index: idx,
        };
        self.http.get_query("/v1/lightning/channels", &query).await
    }
    pub async fn get_channels_geodata(&self) -> Result<serde_json::Value, MempoolError> {
        self.http.get("/v1/lightning/channels-geo").await
    }
    pub async fn get_channels_geodata_by_public_key(
        &self,
        public_key: &str,
    ) -> Result<Vec<serde_json::Value>, MempoolError> {
        self.http
            .get(&format!("/v1/lightning/channels-geo/{}", public_key))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn txids_serialize_as_repeated_array_keys() {
        let txids = vec!["a".to_string(), "b".to_string()];
        let query = txids
            .iter()
            .map(|id| ("txId[]", id.clone()))
            .collect::<Vec<_>>();
        assert_eq!(
            serde_urlencoded::to_string(&query).unwrap(), // allow-unwrap: test setup.
            "txId%5B%5D=a&txId%5B%5D=b"
        );
    }
}
