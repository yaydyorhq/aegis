use crate::error::AppResult;
use crate::listing::{self, ListingPlan, ListingSubmitResult};
use crate::mint::{self, MintTaskRow};

#[tauri::command]
pub async fn listing_prepare(
    item_ids: Vec<i64>,
    price: String,
    duration_days: u32,
) -> AppResult<ListingPlan> {
    listing::prepare(item_ids, price, duration_days).await
}

#[tauri::command]
pub async fn listing_approve(
    item_ids: Vec<i64>,
    price: String,
    duration_days: u32,
) -> AppResult<Vec<MintTaskRow>> {
    listing::enqueue_approvals(item_ids, price, duration_days).await
}

#[tauri::command]
pub async fn listing_submit(
    item_ids: Vec<i64>,
    price: String,
    duration_days: u32,
) -> AppResult<Vec<ListingSubmitResult>> {
    listing::submit(item_ids, price, duration_days).await
}

#[tauri::command]
pub fn approval_list() -> AppResult<Vec<MintTaskRow>> {
    mint::list_approval_tasks()
}
