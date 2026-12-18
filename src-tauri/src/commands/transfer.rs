use crate::error::AppResult;
use crate::mint::{self, MintTaskRow};

#[tauri::command]
pub fn transfer_list() -> AppResult<Vec<MintTaskRow>> {
    mint::list_transfer_tasks()
}

#[tauri::command]
pub fn transfer_enqueue(
    item_ids: Vec<i64>,
    to: String,
    amounts: Option<std::collections::HashMap<i64, u64>>,
    rpc_endpoints: Option<Vec<String>>,
) -> AppResult<Vec<MintTaskRow>> {
    crate::transfer::enqueue_transfers_with_amounts(item_ids, &to, amounts, rpc_endpoints)
}

#[tauri::command]
pub fn transfer_cancel(id: i64) -> AppResult<()> {
    mint::cancel_task(id)
}

#[tauri::command]
pub async fn transfer_retry(id: i64) -> AppResult<MintTaskRow> {
    mint::retry_task(id).await
}
