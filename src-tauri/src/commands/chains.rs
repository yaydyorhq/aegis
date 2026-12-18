use crate::chain::{self, ChainInput, ChainRow, RpcTestResult};
use crate::error::AppResult;

#[tauri::command]
pub fn chain_list() -> AppResult<Vec<ChainRow>> {
    chain::list_chains()
}

/// Accepts camelCase from JS (chainId, rpcUrl, …) as well as snake_case.
#[tauri::command]
pub fn chain_upsert(chain: ChainInput) -> AppResult<ChainRow> {
    chain::upsert_chain(&chain)
}

#[tauri::command]
pub fn chain_delete(id: i64) -> AppResult<()> {
    chain::delete_chain(id)
}

#[tauri::command]
pub async fn chain_test(id: i64) -> AppResult<RpcTestResult> {
    chain::test_chain(id).await
}

#[derive(serde::Serialize)]
pub struct RpcHealthProbeResult {
    pub url: String,
    pub chain_id: Option<i64>,
    pub block_number: Option<u64>,
    pub eth_call_ok: bool,
    pub latency_ms: u64,
    pub error: Option<String>,
}

/// Probe a single RPC endpoint for chainId + eth_call capability.
#[tauri::command]
pub async fn chain_probe(rpc_url: String) -> AppResult<RpcHealthProbeResult> {
    let (cid, block, call_ok, latency, err) = crate::chain::rpc_health_probe(&rpc_url).await;
    Ok(RpcHealthProbeResult {
        url: rpc_url,
        chain_id: cid,
        block_number: block,
        eth_call_ok: call_ok,
        latency_ms: latency,
        error: err,
    })
}

#[tauri::command]
pub fn rpc_endpoint_list(chain_id: Option<i64>) -> AppResult<Vec<chain::RpcEndpointRow>> {
    chain::list_rpc_endpoints(chain_id)
}

#[tauri::command]
pub fn rpc_endpoint_add(
    chain_id: i64,
    url: String,
    label: Option<String>,
) -> AppResult<chain::RpcEndpointRow> {
    chain::add_rpc_endpoint(chain_id, &url, label.as_deref().unwrap_or(""))
}

#[tauri::command]
pub fn rpc_endpoint_delete(id: i64) -> AppResult<()> {
    chain::delete_rpc_endpoint(id)
}

#[tauri::command]
pub fn rpc_endpoint_set_enabled(id: i64, enabled: bool) -> AppResult<()> {
    chain::set_rpc_endpoint_enabled(id, enabled)
}

#[tauri::command]
pub async fn rpc_endpoint_probe(id: i64) -> AppResult<RpcHealthProbeResult> {
    let endpoint = chain::list_rpc_endpoints(None)?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| crate::error::AppError::NotFound(format!("rpc endpoint {id}")))?;
    let (cid, block, call_ok, latency, mut err) =
        crate::chain::rpc_health_probe(&endpoint.url).await;
    if err.is_none() && cid != Some(endpoint.chain_id) {
        err = Some(format!(
            "chain mismatch: expected {}, got {}",
            endpoint.chain_id,
            cid.map(|c| c.to_string())
                .unwrap_or_else(|| "none".to_string())
        ));
    }
    let ok = cid == Some(endpoint.chain_id) && call_ok && err.is_none();
    chain::record_rpc_probe(id, ok, latency)?;
    Ok(RpcHealthProbeResult {
        url: endpoint.url,
        chain_id: cid,
        block_number: block,
        eth_call_ok: call_ok,
        latency_ms: latency,
        error: err,
    })
}
