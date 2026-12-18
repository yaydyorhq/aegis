use crate::error::AppResult;
use crate::mint::{self, MintTaskRow};
use crate::swap::{
    self, RelayIntentStatus, SwapAsset, SwapBatchResult, SwapQuoteResult, WalletTokenBalance,
};

#[tauri::command]
pub fn swap_assets(chain_id: i64) -> AppResult<Vec<SwapAsset>> {
    swap::list_assets(chain_id)
}

#[tauri::command]
pub async fn swap_resolve_token(chain_id: i64, address: String) -> AppResult<SwapAsset> {
    swap::resolve_token(chain_id, &address).await
}

#[tauri::command]
pub async fn swap_balances(
    chain_id: i64,
    token_address: String,
    decimals: u32,
    wallet_ids: Vec<i64>,
) -> AppResult<Vec<WalletTokenBalance>> {
    swap::fetch_balances(chain_id, &token_address, decimals, wallet_ids).await
}

#[tauri::command]
pub async fn swap_quote(
    wallet_id: i64,
    origin_chain_id: i64,
    destination_chain_id: Option<i64>,
    token_in_address: String,
    token_out_address: String,
    amount: String,
    slippage_bps: Option<u32>,
) -> AppResult<SwapQuoteResult> {
    swap::fetch_quote(
        wallet_id,
        origin_chain_id,
        destination_chain_id,
        &token_in_address,
        &token_out_address,
        &amount,
        slippage_bps,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn swap_enqueue(
    wallet_ids: Vec<i64>,
    origin_chain_id: i64,
    destination_chain_id: Option<i64>,
    token_in_address: String,
    token_out_address: String,
    amount_mode: String,
    amount: String,
    slippage_bps: Option<u32>,
    gas_reserve_eth: Option<String>,
    rpc_endpoints: Option<Vec<String>>,
) -> AppResult<SwapBatchResult> {
    swap::enqueue_swaps(
        wallet_ids,
        origin_chain_id,
        destination_chain_id,
        token_in_address,
        token_out_address,
        amount_mode,
        amount,
        slippage_bps,
        gas_reserve_eth,
        rpc_endpoints,
    )
    .await
}

#[tauri::command]
pub fn swap_list() -> AppResult<Vec<MintTaskRow>> {
    mint::list_swap_tasks()
}

#[tauri::command]
pub async fn swap_status(request_id: String) -> AppResult<RelayIntentStatus> {
    swap::poll_relay_status(&request_id).await
}
