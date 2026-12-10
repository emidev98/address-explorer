use crate::clients::mempool::bitcoin::types::{Address, AddressTxsUtxo, Tx};
use crate::clients::mempool::error::MempoolError;
use crate::clients::mempool::http::{encode_path_segment, encode_txid, HttpClient};
use serde::Serialize;
#[derive(Serialize)]
struct TxsQuery<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    after_txid: Option<&'a str>,
}
#[derive(Clone)]
pub struct Addresses {
    http: HttpClient,
}
impl Addresses {
    pub fn new(http: HttpClient) -> Self {
        Self { http }
    }
    pub async fn get_address(&self, address: &str) -> Result<Address, MempoolError> {
        let address = encode_path_segment(address);
        self.http.get(&format!("/address/{address}")).await
    }
    pub async fn get_address_txs(
        &self,
        address: &str,
        after_txid: Option<&str>,
    ) -> Result<Vec<Tx>, MempoolError> {
        let address = encode_path_segment(address);
        let after_txid = match after_txid {
            Some(after) => Some(encode_txid(after)?),
            None => None,
        };
        self.http
            .get_query(
                &format!("/address/{address}/txs"),
                &TxsQuery {
                    after_txid: after_txid.as_deref(),
                },
            )
            .await
    }
    pub async fn get_address_txs_chain(&self, address: &str) -> Result<Vec<Tx>, MempoolError> {
        let address = encode_path_segment(address);
        self.http
            .get(&format!("/address/{address}/txs/chain"))
            .await
    }
    pub async fn get_address_txs_mempool(&self, address: &str) -> Result<Vec<Tx>, MempoolError> {
        let address = encode_path_segment(address);
        self.http
            .get(&format!("/address/{address}/txs/mempool"))
            .await
    }
    pub async fn get_address_txs_utxo(
        &self,
        address: &str,
    ) -> Result<Vec<AddressTxsUtxo>, MempoolError> {
        let address = encode_path_segment(address);
        self.http.get(&format!("/address/{address}/utxo")).await
    }
}
