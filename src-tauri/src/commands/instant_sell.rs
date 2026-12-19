use crate::error::AppResult;
use crate::instant_sell::{self, InstantSellPlan, InstantSellSubmitResult, PlannedInstantSale};
use crate::mint::{self, MintTaskRow};

#[tauri::command]
pub async fn instant_sell_prepare(
    item_ids: Vec<i64>,
    min_price: Option<String>,
) -> AppResult<InstantSellPlan> {
    instant_sell::prepare(item_ids, min_price, None).await
}

#[tauri::command]
pub async fn instant_sell_approve(
    item_ids: Vec<i64>,
    min_price: Option<String>,
    preview: Vec<PlannedInstantSale>,
) -> AppResult<Vec<MintTaskRow>> {
    instant_sell::enqueue_approvals(item_ids, min_price, &preview).await
}

#[tauri::command]
pub async fn instant_sell_submit(
    item_ids: Vec<i64>,
    min_price: Option<String>,
    rpc_endpoints: Option<Vec<String>>,
    preview: Vec<PlannedInstantSale>,
) -> AppResult<InstantSellSubmitResult> {
    instant_sell::submit(item_ids, min_price, rpc_endpoints, &preview).await
}

#[tauri::command]
pub fn instant_sell_list() -> AppResult<Vec<MintTaskRow>> {
    mint::list_instant_sell_tasks()
}
