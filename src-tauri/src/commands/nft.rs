use crate::chain;
use crate::chain::nft::Coverage;
use crate::error::AppResult;
use crate::wallet_store;
use serde::Serialize;
use tauri::Emitter;

fn emit_progress(app: &tauri::AppHandle, phase: &str, done: u64, total: u64) {
    let _ = app.emit(
        "nft-scan-progress",
        serde_json::json!({ "phase": phase, "done": done, "total": total }),
    );
}

#[derive(Serialize)]
pub struct NftScanResult {
    pub wallet_id: Option<i64>,
    pub address: String,
    pub chain_id: i64,
    pub items: Vec<crate::chain::nft::NftItem>,
    pub scanned: usize,
}

fn scan_address(wallet_id: Option<i64>, address: Option<String>) -> AppResult<String> {
    let stored = wallet_id.map(wallet_store::get_wallet).transpose()?.map(|w| w.address);
    let addr = address.as_deref().or(stored.as_deref()).unwrap_or_default().trim().to_ascii_lowercase();
    if addr.len() != 42 || !addr.starts_with("0x") || !addr[2..].bytes().all(|c| c.is_ascii_hexdigit())
        || stored.is_some_and(|w| !w.eq_ignore_ascii_case(&addr)) {
        return Err(crate::error::AppError::Invalid("invalid or mismatched wallet address".into()));
    }
    Ok(addr)
}

fn sync_coverage(filtered: bool, next: Option<&str>, valid: bool) -> Coverage {
    if !filtered && next.is_none() && valid { Coverage::All } else { Coverage::Partial }
}

#[tauri::command]
pub async fn nft_scan(
    app: tauri::AppHandle,
    wallet_id: Option<i64>,
    address: Option<String>,
    chain_id: i64,
    window_blocks: Option<u64>,
) -> AppResult<NftScanResult> {
    let addr = scan_address(wallet_id, address)?;
    let window = window_blocks.unwrap_or(0);
    emit_progress(&app, "logs", 0, 0);
    let progress_app = app.clone();
    let on_progress = move |done: u64, total: u64| {
        emit_progress(&progress_app, "logs", done, total);
    };
    let (owned, sold) = crate::chain::nft::scan_wallet_nfts(&addr, chain_id, window, &on_progress).await?;

    let chains = chain::list_chains()?;
    let chain_row = chains
        .into_iter()
        .find(|c| c.chain_id == chain_id)
        .ok_or_else(|| crate::error::AppError::NotFound(format!("chain {chain_id}")))?;

    // OpenSea presence per unique contract (best-effort): if the collection isn't
    // listed on OpenSea, items simply get no link.
    emit_progress(&app, "opensea", 0, 0);
    let mut opensea_meta: std::collections::HashMap<String, (Option<String>, Option<String>)> =
        std::collections::HashMap::new();
    let os_client = crate::opensea::OpenSeaClient::new().ok();
    if let Some(os) = &os_client {
        let mut uniq: Vec<String> = owned.iter().map(|(c, _)| c.clone()).collect();
        uniq.sort();
        uniq.dedup();
        for contract in &uniq {
            let (ident, slug) = match os
                .resolve_collection(contract, Some(chain_id as u64))
                .await
            {
                Ok(Some(r)) => {
                    let id = if !r.chain_identifier.is_empty() {
                        Some(r.chain_identifier)
                    } else {
                        crate::chain::nft::opensea_chain_slug(chain_id).map(str::to_string)
                    };
                    (id, Some(r.slug))
                }
                _ => (None, None),
            };
            opensea_meta.insert(contract.clone(), (ident, slug));
        }
    }
    emit_progress(&app, "opensea", 1, 1);

    let total = owned.len() as u64;
    let mut items = Vec::new();
    let mut cache_items: Vec<crate::chain::nft::NftCacheItem> = Vec::new();
    for (i, (contract, token_id)) in owned.iter().enumerate() {
        emit_progress(&app, "metadata", i as u64, total);
        let uri = crate::chain::nft::token_uri_chain(chain_id, &chain_row.rpc_url, contract, token_id)
            .await
            .ok()
            .flatten();
        let mut name = None;
        let mut image = None;
        if let Some(u) = uri.as_deref() {
            if let Ok((n, img)) = crate::chain::nft::fetch_metadata(u).await {
                name = n;
                image = img;
            }
        }
        let (ident_opt, slug_opt) = opensea_meta
            .get(contract)
            .cloned()
            .unwrap_or((None, None));
        let opensea_url = ident_opt
            .as_deref()
            .map(|ident| crate::chain::nft::opensea_asset_url(ident, contract, token_id));
        cache_items.push(crate::chain::nft::NftCacheItem {
            contract: contract.clone(),
            token_id: token_id.clone(),
            uri: uri.clone(),
            image: image.clone(),
            name: name.clone(),
            opensea_url: opensea_url.clone(),
            standard: "erc721".into(),
            quantity: 1,
            rarity_rank: None,
            rarity_max: None,
            collection_slug: slug_opt.clone(),
        });
        items.push(crate::chain::nft::NftItem {
            id: 0,
            wallet_id,
            chain_id,
            contract: contract.clone(),
            token_id: token_id.clone(),
            uri,
            image,
            name,
            opensea_url,
            standard: "erc721".into(),
            quantity: 1,
            rarity_rank: None,
            rarity_max: None,
            collection_slug: slug_opt,
            fetched_at: crate::db::now_ms(),
        });
    }
    emit_progress(&app, "metadata", total, total);
    if let Some(os) = &os_client {
        enrich_cache_items_rarity(os, chain_id, &mut cache_items).await;
    }
    let coverage = if window == 0 { Coverage::Erc721 } else { Coverage::Partial };
    crate::chain::nft::update_cache(wallet_id, chain_id, &cache_items, coverage, &sold)?;
    let cached_now = crate::chain::nft::list_cached_nfts(wallet_id)
        .unwrap_or(items)
        .into_iter()
        .filter(|r| r.chain_id == chain_id && (wallet_id.is_some() || cache_items.iter()
            .any(|item| item.contract.eq_ignore_ascii_case(&r.contract) && item.token_id == r.token_id)))
        .collect::<Vec<_>>();
    wallet_store::log_activity(
        "nft.scan",
        &format!(
            "Scanned {} on chain {} — {} NFT(s)",
            addr,
            chain_id,
            cached_now.len()
        ),
        None,
        true,
    );
    Ok(NftScanResult {
        wallet_id,
        address: addr,
        chain_id,
        scanned: cached_now.len(),
        items: cached_now,
    })
}

async fn enrich_cache_items_rarity(
    os: &crate::opensea::OpenSeaClient,
    chain_id: i64,
    items: &mut [crate::chain::nft::NftCacheItem],
) {
    let Some(chain_slug) = crate::chain::nft::opensea_chain_slug(chain_id) else {
        return;
    };
    // Optional collection supply fallback per slug
    let mut slug_supply: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for item in items.iter() {
        if let Some(slug) = &item.collection_slug {
            if !slug.is_empty() && !slug_supply.contains_key(slug) {
                if let Ok(col) = os.rest_get_json(&format!("/collections/{slug}")).await {
                    if let Some(sup) = col
                        .get("total_supply")
                        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
                        .filter(|&n| n > 0)
                    {
                        slug_supply.insert(slug.clone(), sup);
                    }
                }
            }
        }
    }

    for chunk in items.chunks_mut(50) {
        let req_items: Vec<serde_json::Value> = chunk
            .iter()
            .map(|it| {
                serde_json::json!({
                    "chain": chain_slug,
                    "contract": it.contract.to_ascii_lowercase(),
                    "identifier": it.token_id,
                })
            })
            .collect();
        let body = serde_json::json!({ "items": req_items });
        if let Ok(resp) = os.rest_post_json("/nfts/batch", &body).await {
            if let Some(nfts) = resp.get("nfts").and_then(|v| v.as_array()) {
                for nft in nfts {
                    let c = nft
                        .get("contract")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    let tid = nft
                        .get("identifier")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if c.is_empty() || tid.is_empty() {
                        continue;
                    }
                    let rank = nft
                        .get("rarity")
                        .and_then(|r| r.get("rank"))
                        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
                        .filter(|&n| n > 0);
                    let max_rank = nft
                        .get("rarity")
                        .and_then(|r| r.get("max_rank"))
                        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
                        .filter(|&n| n > 0);
                    let os_name = nft
                        .get("name")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                        .filter(|s| !s.is_empty());
                    let os_img = nft
                        .get("display_image_url")
                        .or_else(|| nft.get("image_url"))
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                        .filter(|s| !s.is_empty());
                    let os_std = nft
                        .get("token_standard")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_ascii_lowercase())
                        .filter(|s| s == "erc721" || s == "erc1155");
                    let os_slug = nft
                        .get("collection")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                        .filter(|s| !s.is_empty());
                    for target in chunk.iter_mut() {
                        if target.contract.eq_ignore_ascii_case(&c) && target.token_id == tid {
                            if rank.is_some() {
                                target.rarity_rank = rank;
                            }
                            if max_rank.is_some() {
                                target.rarity_max = max_rank;
                            }
                            if target.name.is_none() {
                                target.name = os_name.clone();
                            }
                            if target.image.is_none() {
                                target.image = os_img.clone();
                            }
                            if let Some(std) = &os_std {
                                target.standard = std.clone();
                            }
                            if target.collection_slug.is_none() {
                                target.collection_slug = os_slug.clone();
                            }
                        }
                    }
                }
            }
        }
        for target in chunk.iter_mut() {
            if target.rarity_max.is_none() {
                if let Some(slug) = &target.collection_slug {
                    if let Some(&sup) = slug_supply.get(slug) {
                        target.rarity_max = Some(sup);
                    }
                }
            }
        }
    }
}

/// Sync a wallet's ERC-721 + ERC-1155 holdings and OpenRarity ranks directly from OpenSea v2 API.
#[tauri::command]
pub async fn nft_sync_opensea(
    app: tauri::AppHandle,
    wallet_id: Option<i64>,
    address: Option<String>,
    chain_id: i64,
    collection_slug: Option<String>,
) -> AppResult<NftScanResult> {
    let addr = scan_address(wallet_id, address)?;
    let chain_slug = crate::chain::nft::opensea_chain_slug(chain_id).ok_or_else(|| {
        crate::error::AppError::Invalid(format!("chain {chain_id} is not supported on OpenSea"))
    })?;
    let os = crate::opensea::OpenSeaClient::new()?;
    emit_progress(&app, "opensea", 0, 0);

    let mut cursor: Option<String> = None;
    let mut cache_items: Vec<crate::chain::nft::NftCacheItem> = Vec::new();
    let slug_filter = collection_slug
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let mut valid = true;
    let base_path = format!("/chain/{chain_slug}/account/{addr}/nfts");
    for _page in 0..10 {
        let mut query: Vec<(&str, &str)> = vec![("limit", "200")];
        if let Some(slug) = &slug_filter {
            query.push(("collection", slug.as_str()));
        }
        if let Some(next) = &cursor {
            query.push(("next", next.as_str()));
        }
        let body = os.rest_get_json_query(&base_path, &query).await?;
        if !body.get("next").is_none_or(|v| v.is_null() || v.is_string()) {
            valid = false;
        }
        if let Some(nfts) = body.get("nfts").and_then(|v| v.as_array()) {
            for nft in nfts {
                let contract = nft
                    .get("contract")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                let token_id = nft
                    .get("identifier")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if contract.is_empty() || token_id.is_empty() {
                    valid = false;
                    continue;
                }
                let standard = nft
                    .get("token_standard")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_ascii_lowercase())
                    .filter(|s| s == "erc721" || s == "erc1155")
                    .unwrap_or_else(|| "erc721".into());
                let quantity = nft
                    .get("quantity")
                    .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
                    .unwrap_or(1)
                    .max(1);
                let name = nft
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .filter(|s| !s.is_empty());
                let image = nft
                    .get("display_image_url")
                    .or_else(|| nft.get("image_url"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .filter(|s| !s.is_empty());
                let uri = nft
                    .get("metadata_url")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .filter(|s| !s.is_empty());
                let opensea_url = nft
                    .get("opensea_url")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        Some(crate::chain::nft::opensea_asset_url(
                            chain_slug, &contract, &token_id,
                        ))
                    });
                let slug = nft
                    .get("collection")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .filter(|s| !s.is_empty());
                let rarity_rank = nft
                    .get("rarity")
                    .and_then(|r| r.get("rank"))
                    .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
                    .filter(|&n| n > 0);
                let rarity_max = nft
                    .get("rarity")
                    .and_then(|r| r.get("max_rank"))
                    .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
                    .filter(|&n| n > 0);
                cache_items.push(crate::chain::nft::NftCacheItem {
                    contract,
                    token_id,
                    uri,
                    image,
                    name,
                    opensea_url,
                    standard,
                    quantity,
                    rarity_rank,
                    rarity_max,
                    collection_slug: slug,
                });
            }
        } else {
            valid = false;
        }
        cursor = body
            .get("next")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .filter(|s| !s.is_empty());
        if cursor.is_none() {
            break;
        }
    }

    enrich_cache_items_rarity(&os, chain_id, &mut cache_items).await;
    emit_progress(&app, "opensea", 1, 1);
    let coverage = sync_coverage(slug_filter.is_some(), cursor.as_deref(), valid);
    crate::chain::nft::update_cache(wallet_id, chain_id, &cache_items, coverage, &[])?;
    let items: Vec<crate::chain::nft::NftItem> = crate::chain::nft::list_cached_nfts(wallet_id)?
        .into_iter()
        .filter(|r| r.chain_id == chain_id && (wallet_id.is_some() || cache_items.iter()
            .any(|item| item.contract.eq_ignore_ascii_case(&r.contract) && item.token_id == r.token_id)))
        .collect();
    wallet_store::log_activity(
        "nft.sync_opensea",
        &format!(
            "Synced {} OpenSea NFT(s) for {} on chain {}",
            cache_items.len(),
            addr,
            chain_id
        ),
        None,
        true,
    );
    Ok(NftScanResult {
        wallet_id,
        address: addr,
        chain_id,
        scanned: cache_items.len(),
        items,
    })
}

/// Enrich rarity_rank and rarity_max on existing cached NFTs via OpenSea batch API.
#[tauri::command]
pub async fn nft_enrich_rarity(
    wallet_id: Option<i64>,
    chain_id: Option<i64>,
) -> AppResult<usize> {
    let os = crate::opensea::OpenSeaClient::new()?;
    let cached = crate::chain::nft::list_cached_nfts(wallet_id)?;
    let mut by_group: std::collections::HashMap<
        (Option<i64>, i64),
        Vec<crate::chain::nft::NftCacheItem>,
    > = std::collections::HashMap::new();
    for item in cached {
        if let Some(cid) = chain_id {
            if item.chain_id != cid {
                continue;
            }
        }
        by_group
            .entry((item.wallet_id, item.chain_id))
            .or_default()
            .push(crate::chain::nft::NftCacheItem {
                contract: item.contract,
                token_id: item.token_id,
                uri: item.uri,
                image: item.image,
                name: item.name,
                opensea_url: item.opensea_url,
                standard: item.standard,
                quantity: item.quantity,
                rarity_rank: item.rarity_rank,
                rarity_max: item.rarity_max,
                collection_slug: item.collection_slug,
            });
    }
    let mut updated = 0usize;
    for ((wid, cid), mut group) in by_group {
        enrich_cache_items_rarity(&os, cid, &mut group).await;
        updated += group.iter().filter(|i| i.rarity_rank.is_some()).count();
        crate::chain::nft::cache_nfts_full(wid, cid, &group)?;
    }
    Ok(updated)
}

#[tauri::command]
pub fn gallery_list(wallet_id: Option<i64>) -> AppResult<Vec<crate::chain::nft::NftItem>> {
    match wallet_id {
        Some(id) => crate::chain::nft::list_cached_nfts(Some(id)),
        None => crate::chain::nft::owned_gallery(),
    }
}

#[tauri::command]
pub async fn nft_metadata(uri: String) -> AppResult<(Option<String>, Option<String>)> {
    crate::chain::nft::fetch_metadata(&uri).await
}

#[test]
fn only_complete_unfiltered_opensea_scans_replace_holdings() {
    assert_eq!(sync_coverage(false, None, true), Coverage::All);
    assert_eq!(sync_coverage(false, Some("more"), true), Coverage::Partial);
    assert_eq!(sync_coverage(true, None, true), Coverage::Partial);
    assert_eq!(sync_coverage(false, None, false), Coverage::Partial);
    assert!(scan_address(None, Some("bad".into())).is_err());
}
