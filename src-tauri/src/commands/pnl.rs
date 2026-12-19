use crate::collection_pnl;
use crate::error::AppResult;
use crate::pnl::{self, PnlHistoryRow, PnlLastScan, PnlScanResult};
use tauri::Emitter;

#[tauri::command]
pub async fn pnl_scan(
    wallet_id: i64,
    chain_id: i64,
    window_blocks: Option<u64>,
) -> AppResult<PnlScanResult> {
    pnl::scan_pnl(wallet_id, chain_id, window_blocks.unwrap_or(50_000)).await
}

#[tauri::command]
pub fn pnl_last_scan(wallet_id: i64) -> AppResult<Option<PnlLastScan>> {
    pnl::last_scan(wallet_id)
}

#[tauri::command]
pub fn pnl_history(wallet_id: i64, limit: Option<u64>) -> AppResult<Vec<PnlHistoryRow>> {
    pnl::history(wallet_id, limit.unwrap_or(20))
}

#[tauri::command]
pub async fn collection_pnl_scan(
    app: tauri::AppHandle,
    contract: String,
    chain_id: i64,
    wallet_ids: Option<Vec<i64>>,
    extra_addresses: Option<Vec<String>>,
    window_blocks: Option<u64>,
    fee_bps: Option<u64>,
) -> AppResult<collection_pnl::CollectionPnlResult> {
    let targets = collection_pnl::resolve_targets(wallet_ids, extra_addresses)?;
    let progress_app = app.clone();
    let on_progress = move |phase: &str, done: u64, total: u64| {
        let _ = progress_app.emit(
            "collection-pnl-progress",
            serde_json::json!({ "phase": phase, "done": done, "total": total }),
        );
    };
    let result = collection_pnl::scan(
        &contract,
        chain_id,
        targets,
        window_blocks.unwrap_or(0),
        fee_bps.unwrap_or(250),
        &on_progress,
    )
    .await?;

    // Persist for the Dashboard "Portfolio performance" panel.
    persist_collection_scan(&result)?;
    Ok(result)
}

fn persist_collection_scan(
    result: &collection_pnl::CollectionPnlResult,
) -> AppResult<()> {
    let payload = serde_json::to_string(result)
        .map_err(|e| crate::error::AppError::Other(e.to_string()))?;
    let contract_lc = result.contract.to_lowercase();
    crate::db::with_conn(|conn| {
        conn.execute(
            "INSERT INTO collection_pnl_scans(contract, chain_id, payload, scanned_at)
             VALUES (?1,?2,?3,?4)",
            rusqlite::params![contract_lc, result.chain_id, payload, result.scanned_at],
        )?;
        Ok(())
    })
}

/// Re-run the LAST Collection PnL scan with identical parameters (contract,
/// wallets, window, fee) — the engine behind the Settings "Portfolio auto
/// re-scan" scheduler. `Ok(None)` when there is nothing to repeat yet.
#[tauri::command]
pub async fn collection_pnl_rescan() -> AppResult<Option<collection_pnl::CollectionPnlResult>> {
    let Some(prev) = collection_pnl_last()? else {
        return Ok(None);
    };
    // Rebuild the exact target list (wallets + externals) from the persisted rows.
    let mut rebuilt: Vec<collection_pnl::Target> = Vec::new();
    for r in &prev.rows {
        rebuilt.push(collection_pnl::Target {
            wallet_id: r.wallet_id,
            label: r.label.clone(),
            address: r.address.clone(),
        });
    }
    if rebuilt.is_empty() {
        return Ok(None);
    }
    let result = collection_pnl::scan(
        &prev.contract,
        prev.chain_id,
        rebuilt,
        prev.window_blocks,
        prev.fee_bps,
        &|_, _, _| {},
    )
    .await?;
    persist_collection_scan(&result)?;
    Ok(Some(result))
}

#[tauri::command]
pub fn collection_pnl_last() -> AppResult<Option<collection_pnl::CollectionPnlResult>> {
    crate::db::with_conn(latest_valid_collection)
}

fn latest_valid_collection(conn: &rusqlite::Connection) -> AppResult<Option<collection_pnl::CollectionPnlResult>> {
    let mut stmt = conn.prepare(
        "SELECT payload FROM collection_pnl_scans ORDER BY scanned_at DESC, id DESC",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        if let Ok(payload) = row.get::<_, String>(0) {
            if let Ok(scan) = serde_json::from_str(&payload) {
                return Ok(Some(scan));
            }
        }
    }
    Ok(None)
}

/// One point of the dashboard net-worth sparkline: a past Collection PnL scan.
#[derive(serde::Serialize)]
pub struct CollectionPnlPoint {
    pub native_symbol: String,
    pub scanned_at: i64,
    pub net_eth: Option<String>,
    pub roi_pct: Option<f64>,
}

/// Recent Collection PnL scans, oldest → newest — the net-worth trail for the
/// dashboard sparkline. Only scans with a computable net carry `net_eth`.
#[tauri::command]
pub fn collection_pnl_history(limit: Option<u32>) -> AppResult<Vec<CollectionPnlPoint>> {
    let lim = limit.unwrap_or(30).min(200);
    let payloads: Vec<String> = crate::db::with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT payload FROM collection_pnl_scans ORDER BY scanned_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([lim], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    })?;
    let mut out = Vec::with_capacity(payloads.len());
    for p in payloads {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&p) else {
            continue;
        };
        out.push(CollectionPnlPoint {
            native_symbol: v.get("native_symbol").and_then(|x| x.as_str()).unwrap_or_default().into(),
            scanned_at: v.get("scanned_at").and_then(|x| x.as_i64()).unwrap_or(0),
            net_eth: v
                .pointer("/totals/net_eth")
                .and_then(|x| x.as_str())
                .map(str::to_string),
            roi_pct: v.pointer("/totals/roi_pct").and_then(|x| x.as_f64()),
        });
    }
    out.reverse();
    Ok(out)
}

#[derive(serde::Serialize)]
pub struct CollectionPnlRecordRow {
    pub id: i64,
    pub contract: String,
    pub chain_id: i64,
    pub scanned_at: i64,
    pub result: collection_pnl::CollectionPnlResult,
}

/// Full list of persisted Collection PnL scan records (newest first) for Monthly & Lifetime PnL views.
#[tauri::command]
pub fn collection_pnl_records(limit: Option<u32>, include_latest: Option<bool>) -> AppResult<Vec<CollectionPnlRecordRow>> {
    let lim = limit.unwrap_or(500).min(2000);
    crate::db::with_conn(|conn| read_records(conn, lim, include_latest.unwrap_or(false)))
}

fn read_records(conn: &rusqlite::Connection, limit: u32, include_latest: bool) -> AppResult<Vec<CollectionPnlRecordRow>> {
    // Keep recent history and add the newest valid record for each collection.
    // Skip duplicate payload decoding once the history window is full.
    let mut stmt = conn.prepare(
        "SELECT id, contract, chain_id, payload, scanned_at FROM collection_pnl_scans
         ORDER BY scanned_at DESC, id DESC",
    )?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    while let Some(row) = rows.next()? {
        let full = out.len() >= limit as usize;
        if full && !include_latest { break; }
        let contract: String = row.get(1)?;
        let chain_id = row.get(2)?;
        let key = (chain_id, contract.to_ascii_lowercase());
        if full && seen.contains(&key) { continue; }
        let Ok(payload) = row.get::<_, String>(3) else { continue };
        let Ok(result) = serde_json::from_str(&payload) else { continue };
        seen.insert(key);
        out.push(CollectionPnlRecordRow {
            id: row.get(0)?, contract, chain_id, scanned_at: row.get(4)?, result,
        });
    }
    Ok(out)
}

#[test]
fn records_skip_corrupt_scans_and_keep_older_collections() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE collection_pnl_scans(id INTEGER PRIMARY KEY, contract, chain_id, payload, scanned_at)").unwrap();
    let payload = serde_json::json!({
        "contract":"a","chain_id":1,"native_symbol":"ETH","window_blocks":0,"from_block":0,"to_block":1,
        "fee_bps":250,"rows":[],"warnings":[],"scanned_at":1,
        "totals":{"wallets":0,"minted":0,"bought":0,"sold":0,"holding":0,"balance":0,
                  "spent_eth":"0","gas_eth":"0","realized_eth":"0","basis_incomplete":false,"unpriced_sales":0}
    });
    for contract in ["b", "A", "a"] {
        let mut record = payload.clone();
        record["contract"] = contract.into();
        db.execute("INSERT INTO collection_pnl_scans(contract,chain_id,payload,scanned_at) VALUES(?1,1,?2,1)",
            rusqlite::params![contract, record.to_string()]).unwrap();
    }
    db.execute("INSERT INTO collection_pnl_scans VALUES(4,'a',1,'bad',2)", []).unwrap();
    assert_eq!(latest_valid_collection(&db).unwrap().unwrap().contract, "a");
    let rows = read_records(&db, 1, true).unwrap();
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![3,1]);
    assert_eq!(read_records(&db, 1, false).unwrap().len(), 1);
}

#[tauri::command]
pub fn collection_pnl_delete(id: i64) -> AppResult<()> {
    crate::db::with_conn(|conn| {
        conn.execute("DELETE FROM collection_pnl_scans WHERE id = ?1", [id])?;
        Ok(())
    })
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct EthUsdtQuote {
    pub price: f64,
    pub updated_at: String,
    pub source: String,
    pub fetched_at_ms: i64,
}

static ETH_QUOTE_CACHE: once_cell::sync::Lazy<std::sync::Mutex<Option<EthUsdtQuote>>> =
    once_cell::sync::Lazy::new(|| std::sync::Mutex::new(None));

const QUOTE_TTL_MS: i64 = 60_000;
const CMC_CONVERSION_URL: &str =
    "https://pro-api.coinmarketcap.com/v2/tools/price-conversion?amount=1&id=1027&convert=USDT";

#[tauri::command]
pub async fn eth_usdt_quote(probe: Option<bool>) -> AppResult<EthUsdtQuote> {
    let is_probe = probe.unwrap_or(false);
    let now = crate::db::now_ms();
    if !is_probe {
        if let Ok(guard) = ETH_QUOTE_CACHE.lock() {
            if let Some(cached) = guard.as_ref() {
                if now.saturating_sub(cached.fetched_at_ms) < QUOTE_TTL_MS {
                    return Ok(cached.clone());
                }
            }
        }
    }

    let client = reqwest::Client::builder()
        .redirect(crate::commands::api_keys::credential_redirects())
        .timeout(std::time::Duration::from_secs(12))
        .user_agent("Aegis/0.2")
        .build()
        .map_err(|e| crate::error::AppError::Other(format!("http client: {e}")))?;

    let pool = crate::credentials::KeyPool::load("coinmarketcap");
    let mut cmc_candidates: Vec<(Option<i64>, zeroize::Zeroizing<String>)> = Vec::new();
    for _ in 0..pool.len() {
        if let Some(entry) = pool.current() {
            cmc_candidates.push((Some(entry.id), entry.key.clone()));
            pool.rotate();
        }
    }
    if cmc_candidates.is_empty() {
        if let Ok(env_key) = std::env::var("CMC_API_KEY") {
            let trimmed = env_key.trim().to_string();
            if !trimmed.is_empty() {
                cmc_candidates.push((None, zeroize::Zeroizing::new(trimmed)));
            }
        }
    }

    let mut last_cmc_err: Option<String> = None;
    for (cred_id, key) in cmc_candidates {
        let resp = match client
            .get(CMC_CONVERSION_URL)
            .header("Accept", "application/json")
            .header("X-CMC_PRO_API_KEY", key.as_str())
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                let msg = cmc_error(&format!("CoinMarketCap transport: {e}"), &key);
                if let Some(id) = cred_id {
                    pool.mark_error(id, &msg);
                }
                last_cmc_err = Some(msg);
                continue;
            }
        };
        let status = resp.status().as_u16();
        let body: serde_json::Value = match resp.json().await {
            Ok(b) => b,
            Err(e) => {
                let msg = cmc_error(&format!("CoinMarketCap decode: {e}"), &key);
                if let Some(id) = cred_id {
                    pool.mark_error(id, &msg);
                }
                last_cmc_err = Some(msg);
                continue;
            }
        };
        if !(200..300).contains(&status) {
            let msg = body
                .pointer("/status/error_message")
                .and_then(|v| v.as_str())
                .unwrap_or("CoinMarketCap HTTP error");
            let full = cmc_error(&format!("CoinMarketCap HTTP {status}: {msg}"), &key);
            if let Some(id) = cred_id {
                pool.mark_error(id, &full);
            }
            last_cmc_err = Some(full);
            continue;
        }
        let quote_node = body
            .get("data")
            .and_then(|d| if d.is_array() { d.get(0) } else { Some(d) })
            .and_then(|d| d.pointer("/quote/USDT"));
        let Some(price) = quote_node
            .and_then(|q| q.get("price"))
            .and_then(|v| v.as_f64())
            .filter(|p| p.is_finite() && *p > 0.0)
        else {
            last_cmc_err =
                Some("CoinMarketCap response did not include a valid ETH/USDT price".into());
            continue;
        };
        let updated_at = quote_node
            .and_then(|q| q.get("last_updated"))
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());
        if let Some(id) = cred_id {
            pool.mark_used(id);
        }
        let quote = EthUsdtQuote {
            price,
            updated_at,
            source: "coinmarketcap".into(),
            fetched_at_ms: now,
        };
        if let Ok(mut guard) = ETH_QUOTE_CACHE.lock() {
            *guard = Some(quote.clone());
        }
        return Ok(quote);
    }

    // Public spot fallback when no CoinMarketCap key is configured or all CMC keys failed
    if let Ok(resp) = client
        .get("https://api.coinbase.com/v2/prices/ETH-USD/spot")
        .send()
        .await
    {
        if let Ok(body) = resp.json::<serde_json::Value>().await {
            if let Some(price) = body
                .pointer("/data/amount")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|p| p.is_finite() && *p > 0.0)
            {
                let quote = EthUsdtQuote {
                    price,
                    updated_at: chrono::Utc::now().to_rfc3339(),
                    source: "coinbase".into(),
                    fetched_at_ms: now,
                };
                if let Ok(mut guard) = ETH_QUOTE_CACHE.lock() {
                    *guard = Some(quote.clone());
                }
                return Ok(quote);
            }
        }
    }

    Err(crate::error::AppError::Other(last_cmc_err.unwrap_or_else(
        || "Configure a CoinMarketCap API key in API Keys for ETH/USDT pricing".into(),
    )))
}


fn cmc_error(message: &str, key: &str) -> String {
    crate::commands::api_keys::safe_provider_error(message, key)
}

#[test]
fn cmc_errors_hide_echoed_keys_and_urls() {
    let msg = cmc_error("key fixture https://cmc.invalid/path?token=hidden", "fixture");
    assert!(!msg.contains("fixture") && !msg.contains("hidden"));
}
