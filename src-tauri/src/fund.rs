use crate::chain::{self, erc20};
use crate::error::{AppError, AppResult};
use crate::mint::{sign_eip1559, SignParams};
use crate::wallet_store;
use alloy::primitives::U256;
use serde::Serialize;
use std::collections::HashSet;
use std::sync::Mutex;

static RUNNERS: once_cell::sync::Lazy<Mutex<HashSet<i64>>> =
    once_cell::sync::Lazy::new(|| Mutex::new(HashSet::new()));
static ADMISSION: Mutex<()> = Mutex::new(());
static SIGNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

// One runner per job. This ownership marker never locks another job out of polling.
struct RunGuard(i64);

impl Drop for RunGuard {
    fn drop(&mut self) {
        RUNNERS.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

fn try_claim_runner(id: i64) -> Option<RunGuard> {
    let mut runners = RUNNERS.lock().unwrap_or_else(|e| e.into_inner());
    if runners.insert(id) { Some(RunGuard(id)) } else { None }
}

const ACTIVE: &str = "status = 'running' OR (status = 'stopped' AND EXISTS(
    SELECT 1 FROM fund_txs t WHERE t.job_id = fund_jobs.id
    AND t.status IN ('signing','broadcasting','confirming')))";

#[derive(Serialize, Clone)]
pub struct FundJobRow {
    pub id: i64,
    pub mode: String,
    pub amount_mode: String,
    pub asset: String,
    pub chain_id: i64,
    pub amount_wei: String,
    pub anchor_wallet_id: i64,
    pub peer_wallet_ids: Vec<i64>,
    pub status: String,
    pub total_count: i64,
    pub success_count: i64,
    pub failed_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Serialize, Clone)]
pub struct FundTxRow {
    pub id: i64,
    pub job_id: i64,
    pub seq: i64,
    pub kind: String,
    pub wallet_id: i64,
    pub from_address: String,
    pub to_address: String,
    pub amount_wei: String,
    pub status: String,
    pub tx_hash: Option<String>,
    pub error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    /// Receipt-poll attempts accumulated across runner re-entries.
    pub poll_attempts: i64,
}

#[derive(Clone)]
pub struct FundStartArgs {
    pub mode: String,
    pub amount_mode: String,
    pub asset: String,
    pub chain_id: i64,
    pub amount_wei: String,
    pub anchor_wallet_id: i64,
    pub peer_wallet_ids: Vec<i64>,
}

#[derive(Serialize)]
pub struct FundPreviewRow {
    pub wallet_id: i64,
    pub from_address: String,
    pub to_address: String,
    pub balance_wei: String,
    pub send_wei: String,
    pub skip_reason: Option<String>,
}

#[derive(Serialize)]
pub struct FundPreview {
    pub rows: Vec<FundPreviewRow>,
    pub total_send_wei: String,
    pub is_native: bool,
    pub decimals: u8,
    pub symbol: String,
    pub warnings: Vec<String>,
}

const JOB_COLS: &str =
    "id, mode, amount_mode, asset, chain_id, amount_wei, anchor_wallet_id, peer_wallet_ids, status, total_count, success_count, failed_count, created_at, updated_at";
const TX_COLS: &str =
    "id, job_id, seq, kind, wallet_id, from_address, to_address, amount_wei, status, tx_hash, error, created_at, updated_at, poll_attempts";

fn validate_mode_args(mode: &str, amount_mode: &str) -> AppResult<()> {
    if mode != "disperse" && mode != "consolidate" {
        return Err(AppError::Invalid(
            "mode must be disperse|consolidate".into(),
        ));
    }
    if amount_mode != "fixed" && amount_mode != "target" {
        return Err(AppError::Invalid(
            "amount_mode must be fixed|target".into(),
        ));
    }
    Ok(())
}

fn parse_u256(s: &str) -> AppResult<U256> {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x") {
        U256::from_str_radix(h, 16).map_err(|_| AppError::Invalid(format!("bad hex amount: {s}")))
    } else {
        t.parse::<U256>()
            .map_err(|_| AppError::Invalid(format!("bad amount: {s}")))
    }
}

fn is_valid_address(s: &str) -> bool {
    s.len() == 42 && s.starts_with("0x") && s[2..].chars().all(|c| c.is_ascii_hexdigit())
}

fn short_addr(a: &str) -> String {
    if a.len() >= 10 {
        format!("{}…{}", &a[..6], &a[a.len() - 4..])
    } else {
        a.to_string()
    }
}

/// Pure amount math shared by preview and the runner.
/// `Err(reason)` marks the transfer as skippable (already at target / dust).
pub fn calc_send_wei(
    amount_mode: &str,
    kind: &str,
    configured: U256,
    sender_token_bal: U256,
    dest_token_bal: U256,
    gas_cost_native: U256,
    is_native: bool,
) -> Result<U256, &'static str> {
    match amount_mode {
        "fixed" => {
            if configured == 0 {
                return Err("amount is zero");
            }
            if sender_token_bal < configured {
                return Err("insufficient balance");
            }
            // Native fixed: sender must also cover gas on top of the send.
            if is_native
                && gas_cost_native > 0
                && sender_token_bal < configured.saturating_add(gas_cost_native)
            {
                return Err("insufficient for amount + gas");
            }
            Ok(configured)
        }
        "target" => match kind {
            "disperse" => {
                if dest_token_bal >= configured {
                    return Err("already at target");
                }
                let send = configured - dest_token_bal;
                if send == 0 {
                    return Err("already at target");
                }
                if sender_token_bal < send {
                    return Err("insufficient balance");
                }
                Ok(send)
            }
            "consolidate" => {
                if sender_token_bal <= configured {
                    return Err("below target");
                }
                let mut send = sender_token_bal - configured;
                if is_native {
                    if send <= gas_cost_native {
                        return Err("dust after gas");
                    }
                    send -= gas_cost_native;
                }
                Ok(send)
            }
            _ => Err("bad kind"),
        },
        _ => Err("bad amount mode"),
    }
}

fn map_job(r: &rusqlite::Row) -> rusqlite::Result<FundJobRow> {
    let peers_json: String = r.get(7)?;
    let peer_wallet_ids: Vec<i64> = serde_json::from_str(&peers_json).unwrap_or_default();
    Ok(FundJobRow {
        id: r.get(0)?,
        mode: r.get(1)?,
        amount_mode: r.get(2)?,
        asset: r.get(3)?,
        chain_id: r.get(4)?,
        amount_wei: r.get(5)?,
        anchor_wallet_id: r.get(6)?,
        peer_wallet_ids,
        status: r.get(8)?,
        total_count: r.get(9)?,
        success_count: r.get(10)?,
        failed_count: r.get(11)?,
        created_at: r.get(12)?,
        updated_at: r.get(13)?,
    })
}

fn map_tx(r: &rusqlite::Row) -> rusqlite::Result<FundTxRow> {
    Ok(FundTxRow {
        id: r.get(0)?,
        job_id: r.get(1)?,
        seq: r.get(2)?,
        kind: r.get(3)?,
        wallet_id: r.get(4)?,
        from_address: r.get(5)?,
        to_address: r.get(6)?,
        amount_wei: r.get(7)?,
        status: r.get(8)?,
        tx_hash: r.get(9)?,
        error: r.get(10)?,
        created_at: r.get(11)?,
        updated_at: r.get(12)?,
        poll_attempts: r.get(13)?,
    })
}

pub fn get_job(id: i64) -> AppResult<FundJobRow> {
    crate::db::with_conn(|conn| {
        let sql = format!("SELECT {JOB_COLS} FROM fund_jobs WHERE id = ?1");
        let mut stmt = conn.prepare(&sql)?;
        stmt.query_row([id], map_job).map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => {
                AppError::NotFound(format!("fund job {id}"))
            }
            other => AppError::Db(other),
        })
    })
}

pub fn list_job_txs(job_id: i64) -> AppResult<Vec<FundTxRow>> {
    crate::db::with_conn(|conn| {
        let sql = format!(
            "SELECT {TX_COLS} FROM fund_txs WHERE job_id = ?1 ORDER BY seq ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([job_id], map_tx)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    })
}

pub fn active_job() -> AppResult<Option<FundJobRow>> {
    crate::db::with_conn(|conn| {
        let sql = format!(
            "SELECT {JOB_COLS} FROM fund_jobs WHERE {ACTIVE}
             ORDER BY (status = 'running') DESC, id DESC LIMIT 1"
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query_map([], map_job)?;
        match rows.next() {
            Some(r) => Ok(Some(r?)),
            None => Ok(None),
        }
    })
}

fn refresh_counts(job_id: i64) {
    let _ = crate::db::with_conn(|conn| {
        conn.execute(
            "UPDATE fund_jobs SET
                success_count = (SELECT COUNT(*) FROM fund_txs WHERE job_id = ?1 AND status = 'confirmed'),
                failed_count = (SELECT COUNT(*) FROM fund_txs WHERE job_id = ?1 AND status IN ('failed','skipped')),
                updated_at = ?2
             WHERE id = ?1",
            rusqlite::params![job_id, crate::db::now_ms()],
        )?;
        Ok(())
    });
}

fn set_tx_status(
    tx_id: i64,
    status: &str,
    tx_hash: Option<&str>,
    error: Option<&str>,
    amount_wei: Option<&str>,
) {
    let now = crate::db::now_ms();
    // Same rule as mint_tasks.error: transport errors carry the endpoint URL,
    // and RPC URLs can hold API keys — redact before persisting.
    let error = error.map(crate::chain::redact_urls_in);
    let mut job_id = 0i64;
    let _ = crate::db::with_conn(|conn| {
        conn.execute(
            "UPDATE fund_txs SET
                status = ?1,
                tx_hash = COALESCE(?2, tx_hash),
                error = ?3,
                amount_wei = COALESCE(?4, amount_wei),
                updated_at = ?5
             WHERE id = ?6",
            rusqlite::params![status, tx_hash, error, amount_wei, now, tx_id],
        )?;
        job_id = conn
            .query_row("SELECT job_id FROM fund_txs WHERE id = ?1", [tx_id], |r| {
                r.get(0)
            })
            .unwrap_or(0);
        Ok(())
    });
    if job_id > 0 {
        refresh_counts(job_id);
    }
}

fn validate_args(a: &FundStartArgs) -> AppResult<()> {
    if !crate::vault::is_unlocked()? {
        return Err(AppError::VaultLocked);
    }
    validate_mode_args(&a.mode, &a.amount_mode)?;
    if a.chain_id <= 0 {
        return Err(AppError::Invalid("chain_id required".into()));
    }
    if a.peer_wallet_ids.is_empty() {
        return Err(AppError::Invalid("select at least one peer wallet".into()));
    }
    if a.anchor_wallet_id <= 0 {
        return Err(AppError::Invalid("anchor wallet required".into()));
    }
    let mut uniq = std::collections::HashSet::new();
    for id in &a.peer_wallet_ids {
        if !uniq.insert(*id) {
            return Err(AppError::Invalid(format!(
                "duplicate peer wallet {id} in selection"
            )));
        }
    }
    if a.peer_wallet_ids.contains(&a.anchor_wallet_id) {
        return Err(AppError::Invalid(
            "anchor wallet must not appear in the peer list".into(),
        ));
    }
    let asset = a.asset.trim();
    if asset != "native" && !is_valid_address(asset) {
        return Err(AppError::Invalid(
            "asset must be 'native' or a 0x token address".into(),
        ));
    }
    if a.amount_wei.trim().is_empty() {
        return Err(AppError::Invalid("amount required".into()));
    }
    let amount = parse_u256(&a.amount_wei)?;
    if a.amount_mode == "fixed" && amount == 0 {
        return Err(AppError::Invalid("amount must be > 0".into()));
    }
    // Every wallet must exist.
    wallet_store::get_wallet(a.anchor_wallet_id)?;
    for id in &a.peer_wallet_ids {
        wallet_store::get_wallet(*id)?;
    }
    let chains = chain::list_chains()?;
    if !chains.iter().any(|c| c.chain_id == a.chain_id) {
        return Err(AppError::NotFound(format!("chain {}", a.chain_id)));
    }
    Ok(())
}

/// Build job + tx rows without spawning the runner (testable offline).
pub fn create_job(a: FundStartArgs) -> AppResult<FundJobRow> {
    validate_args(&a)?;
    let is_disperse = a.mode == "disperse";
    let now = crate::db::now_ms();
    let peers_json = serde_json::to_string(&a.peer_wallet_ids)
        .map_err(|_| AppError::Other("serialize peers".into()))?;

    let job_id = crate::db::with_conn(|conn| {
        let conn = conn.unchecked_transaction()?;
        conn.execute(
            "INSERT INTO fund_jobs(
                mode, amount_mode, asset, chain_id, amount_wei,
                anchor_wallet_id, peer_wallet_ids, status,
                total_count, success_count, failed_count, created_at, updated_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,'running',?8,0,0,?9,?9)",
            rusqlite::params![
                a.mode,
                a.amount_mode,
                a.asset.trim(),
                a.chain_id,
                a.amount_wei.trim(),
                a.anchor_wallet_id,
                peers_json,
                a.peer_wallet_ids.len() as i64,
                now,
            ],
        )?;
        let job_id = conn.last_insert_rowid();
        let address = |id: i64| {
            conn.query_row("SELECT address FROM wallets WHERE id=?1", [id], |r| r.get::<_, String>(0))
        };
        let anchor = address(a.anchor_wallet_id)?;
        let kind = if is_disperse { "disperse" } else { "consolidate" };
        // Fixed amounts are known up front so the progress table can show them
        // before broadcast; target amounts are filled in when the runner calculates.
        let initial_amount = if a.amount_mode == "fixed" {
            a.amount_wei.trim()
        } else {
            "0"
        };
        for (i, peer_id) in a.peer_wallet_ids.iter().enumerate() {
            let peer = address(*peer_id)?;
            let (from, to) = if is_disperse {
                (&anchor, &peer)
            } else {
                (&peer, &anchor)
            };
            let seq = i as i64 + 1;
            // disperse: anchor sends → anchor signs; consolidate: peer sends → peer signs
            let signer_wallet_id = if is_disperse { a.anchor_wallet_id } else { *peer_id };
            conn.execute(
                "INSERT INTO fund_txs(
                    job_id, seq, kind, wallet_id, from_address, to_address,
                    amount_wei, status, created_at, updated_at
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,'pending',?8,?8)",
                rusqlite::params![
                    job_id,
                    seq,
                    kind,
                    signer_wallet_id,
                    from,
                    to,
                    initial_amount,
                    now
                ],
            )?;
        }
        conn.commit()?;
        Ok(job_id)
    })?;

    wallet_store::log_activity(
        "fund.start",
        &format!(
            "Fund job #{job_id} {} {} x {} on chain {} ({} txs)",
            a.mode,
            a.amount_mode,
            a.amount_wei.trim(),
            a.chain_id,
            a.peer_wallet_ids.len()
        ),
        None,
        true,
    );
    get_job(job_id)
}

fn runner_error(id: i64, error: &AppError) {
    let msg = chain::redact_urls_in(&format!("Fund job #{id} runner error: {error}"));
    crate::logging::error("fund", &msg);
    wallet_store::log_activity("fund.error", &msg, None, false);
}

fn spawn_runner(guard: RunGuard) {
    tauri::async_runtime::spawn(async move {
        let id = guard.0;
        loop {
            match run_job_loop(id).await {
                Ok(()) | Err(AppError::NotFound(_)) => break,
                Err(e) => {
                    runner_error(id, &e);
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                }
            }
        }
        drop(guard);
    });
}

/// Serialize admission of new jobs while stopped jobs settle independently.
pub fn start(a: FundStartArgs) -> AppResult<FundJobRow> {
    let _admission = ADMISSION.lock().unwrap_or_else(|e| e.into_inner());
    if active_job()?.is_some_and(|job| job.status == "running") {
        return Err(AppError::Other("a fund job is already running — stop it first".into()));
    }
    let job = create_job(a)?;
    if let Some(guard) = try_claim_runner(job.id) {
        spawn_runner(guard);
    }
    Ok(job)
}

pub fn stop_job(job_id: i64) -> AppResult<FundJobRow> {
    crate::db::with_conn(|conn| {
        let tx = conn.unchecked_transaction()?;
        let now = crate::db::now_ms();
        if tx.execute(
            "UPDATE fund_jobs SET status = 'stopped', updated_at = ?1
             WHERE id = ?2 AND status = 'running'",
            rusqlite::params![now, job_id],
        )? != 1 {
            return Err(AppError::Invalid(format!("job {job_id} is not running")));
        }
        tx.execute(
            "UPDATE fund_txs SET status = 'skipped', error = 'stopped by user', updated_at = ?1
             WHERE job_id = ?2 AND status = 'pending' AND tx_hash IS NULL",
            rusqlite::params![now, job_id],
        )?;
        tx.commit()?;
        Ok(())
    })?;
    refresh_counts(job_id);
    wallet_store::log_activity(
        "fund.stop",
        &format!("Stopped fund job #{job_id}"),
        None,
        true,
    );
    get_job(job_id)
}

fn recoverable_jobs() -> AppResult<Vec<i64>> {
    crate::db::with_conn(|conn| {
        let mut stmt = conn.prepare(&format!(
            "SELECT id FROM fund_jobs WHERE {ACTIVE}
             ORDER BY EXISTS(SELECT 1 FROM fund_txs t WHERE t.job_id=fund_jobs.id
                 AND t.tx_hash IS NOT NULL AND t.status IN ('signing','broadcasting','confirming')) DESC, id"
        ))?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    })
}

pub fn recover_stale() {
    let _admission = ADMISSION.lock().unwrap_or_else(|e| e.into_inner());
    let jobs = match recoverable_jobs() {
        Ok(ids) => ids,
        Err(e) => {
            crate::logging::error("fund", &chain::redact_urls_in(&format!("Fund recovery: {e}")));
            return;
        }
    };
    for id in jobs {
        let Some(guard) = try_claim_runner(id) else { continue };
        let result = crate::db::with_conn(|conn| {
            conn.execute(
                "UPDATE fund_txs SET status = CASE WHEN tx_hash IS NULL THEN 'failed' ELSE 'confirming' END,
                        error = 'interrupted by restart', updated_at = ?1
                 WHERE job_id = ?2 AND status = 'signing'",
                rusqlite::params![crate::db::now_ms(), id],
            )?;
            Ok(())
        });
        if let Err(e) = result {
            runner_error(id, &e);
            continue;
        }
        refresh_counts(id);
        if !cfg!(test) {
            spawn_runner(guard);
        }
    }
}

async fn check_chain(rpc: &str, expected: i64) -> AppResult<()> {
    let actual = chain::eth_chain_id(rpc).await?;
    if actual != expected {
        return Err(AppError::Rpc(format!("expected chain {expected}, got {actual}")));
    }
    Ok(())
}

fn parse_native_balance(value: &str) -> AppResult<U256> {
    let digits = value.strip_prefix("0x")
        .filter(|s| (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| AppError::Rpc("malformed native balance".into()))?;
    U256::from_str_radix(digits, 16).map_err(|_| AppError::Rpc("bad native balance".into()))
}

async fn native_balance(rpc: &str, address: &str) -> AppResult<U256> {
    parse_native_balance(&chain::native_balance(rpc, address).await?)
}

async fn balances(
    rpc: &str, asset: &str, sender: &str, recipient: &str, top_up: bool,
) -> AppResult<(U256, U256, U256)> {
    let native = native_balance(rpc, sender).await?;
    let source = if asset == "native" {
        native
    } else {
        erc20::balance_of(rpc, asset, sender).await?
    };
    let destination = if !top_up {
        U256::ZERO // Ignored by fixed transfers and consolidation.
    } else if asset == "native" {
        native_balance(rpc, recipient).await?
    } else {
        erc20::balance_of(rpc, asset, recipient).await?
    };
    Ok((native, source, destination))
}

async fn process_one_tx(tx: &FundTxRow, job: &FundJobRow) -> AppResult<()> {
    // Polling needs neither a signer nor the global signing lock.
    if let Some(hash) = tx.tx_hash.as_deref() {
        return poll_receipt(tx.id, hash, job.chain_id).await;
    }
    if tx.status != "pending" {
        return Err(AppError::Other("in-flight transfer missing its hash".into()));
    }
    if job.status != "running" || !crate::vault::is_unlocked()? {
        return Ok(());
    }
    let _signing = SIGNING.lock().await;
    if !crate::vault::is_unlocked()? {
        return Ok(());
    }
    let claimed = crate::db::with_conn(|conn| {
        let n = conn.execute(
            "UPDATE fund_txs SET status='signing', updated_at=?1
             WHERE id=?2 AND status='pending' AND tx_hash IS NULL
               AND EXISTS(SELECT 1 FROM fund_jobs WHERE id=fund_txs.job_id AND status='running')",
            rusqlite::params![crate::db::now_ms(), tx.id],
        )?;
        Ok(n > 0)
    })?;
    if !claimed {
        return Ok(());
    }

    let fail = |msg: String| {
        let msg = chain::redact_urls_in(&msg);
        set_tx_status(tx.id, "failed", None, Some(&msg), None);
        crate::logging::error("fund", &format!("Fund tx #{} failed: {msg}", tx.id));
        wallet_store::log_activity(
            "fund.failed",
            &format!("Fund tx #{} failed: {msg}", tx.id),
            None,
            false,
        );
    };

    let chains = chain::list_chains()?;
    let chain_row = chains
        .into_iter()
        .find(|c| c.chain_id == job.chain_id)
        .ok_or_else(|| AppError::NotFound(format!("chain {}", job.chain_id)))?;

    // Single-call sites (balances, gas, nonce, send) use the chain's PRIMARY
    // endpoint — the raw rpc_url can be a comma-separated endpoint list, which
    // is only valid after endpoint_list() splits it. poll_receipt rotates.
    let primary = chain::rpc_candidates(job.chain_id, &chain_row.rpc_url)
        .into_iter()
        .next()
        .unwrap_or_else(|| chain_row.rpc_url.clone());

    // Resolves the wallet row (existence check) before any signing work.
    if let Err(e) = wallet_store::get_wallet(tx.wallet_id) {
        fail(format!("wallet: {e}"));
        return Ok(());
    }
    let is_native = job.asset == "native";
    let configured = match parse_u256(&job.amount_wei) {
        Ok(v) => v,
        Err(e) => {
            fail(format!("amount: {e}"));
            return Ok(());
        }
    };

    check_chain(&primary, job.chain_id).await?;
    let (sender_native, sender_token_bal, dest_token_bal) = balances(
        &primary, &job.asset, &tx.from_address, &tx.to_address,
        job.mode == "disperse" && job.amount_mode == "target",
    ).await?;

    // Build tx payload for estimate
    let native_value_u128 = |v: U256| -> AppResult<u128> {
        u128::try_from(v).map_err(|_| AppError::Invalid("amount exceeds u128".into()))
    };

    let (tx_to, tx_data, value_for_estimate) = if is_native {
        let v = match calc_send_wei(
            &job.amount_mode,
            &tx.kind,
            configured,
            sender_token_bal,
            dest_token_bal,
            U256::ZERO,
            true,
        ) {
            Ok(v) => v,
            Err(reason) => {
                set_tx_status(tx.id, "skipped", None, Some(reason), None);
                return Ok(());
            }
        };
        (tx.to_address.clone(), "0x".to_string(), v)
    } else {
        let v = match calc_send_wei(
            &job.amount_mode,
            &tx.kind,
            configured,
            sender_token_bal,
            dest_token_bal,
            U256::ZERO,
            false,
        ) {
            Ok(v) => v,
            Err(reason) => {
                set_tx_status(tx.id, "skipped", None, Some(reason), None);
                return Ok(());
            }
        };
        let cd = match erc20::encode_transfer(&tx.to_address, v) {
            Ok(c) => c,
            Err(e) => {
                fail(format!("encode transfer: {e}"));
                return Ok(());
            }
        };
        (job.asset.clone(), cd, U256::ZERO)
    };

    let gas_price = match chain::gas_price(&primary).await {
        Ok(p) => p.saturating_mul(110) / 100,
        Err(e) => {
            fail(format!("gasPrice: {e}"));
            return Ok(());
        }
    };
    let tip = {
        let t = gas_price / 10;
        if t == 0 {
            gas_price.min(1)
        } else {
            t
        }
    };

    let estimate_payload = serde_json::json!({
        "from": tx.from_address,
        "to": tx_to,
        "data": if tx_data == "0x" { serde_json::json!("0x") } else { serde_json::json!(tx_data) },
        "value": format!("0x{:x}", value_for_estimate),
    });
    let gas = match chain::estimate_gas(&primary, estimate_payload).await {
        Ok(g) => g.saturating_mul(115) / 100,
        Err(_) => {
            if is_native {
                21_000
            } else {
                65_000
            }
        }
    };

    let gas_cost_native = U256::from(gas) * U256::from(gas_price);
    // Recompute amount now that gas is known (consolidate-target native).
    let send_amount = if is_native {
        match calc_send_wei(
            &job.amount_mode,
            &tx.kind,
            configured,
            sender_token_bal,
            dest_token_bal,
            gas_cost_native,
            true,
        ) {
            Ok(v) => v,
            Err(reason) => {
                set_tx_status(tx.id, "skipped", None, Some(reason), None);
                return Ok(());
            }
        }
    } else {
        match calc_send_wei(
            &job.amount_mode,
            &tx.kind,
            configured,
            sender_token_bal,
            dest_token_bal,
            gas_cost_native,
            false,
        ) {
            Ok(v) => v,
            Err(reason) => {
                set_tx_status(tx.id, "skipped", None, Some(reason), None);
                return Ok(());
            }
        }
    };

    // Final balance gates
    let need_native = if is_native {
        send_amount + gas_cost_native
    } else {
        gas_cost_native
    };
    if sender_native < need_native {
        fail(format!(
            "insufficient native balance for {}",
            if is_native { "amount + gas" } else { "gas" }
        ));
        return Ok(());
    }
    if is_native && sender_token_bal < send_amount {
        fail("insufficient balance".into());
        return Ok(());
    }

    // Persist the calculated amount so the UI can show it while signing.
    set_tx_status(tx.id, "signing", None, None, Some(&send_amount.to_string()));

    let value_u = if is_native {
        match native_value_u128(send_amount) {
            Ok(v) => v,
            Err(e) => {
                fail(format!("{e}"));
                return Ok(());
            }
        }
    } else {
        0
    };

    let chain_nonce = match chain::get_transaction_count(&primary, &tx.from_address).await
    {
        Ok(n) => n,
        Err(e) => {
            fail(format!("nonce: {e}"));
            return Ok(());
        }
    };
    // Mint lanes sign from the same wallet: one allocator keeps both from
    // handing out the same nonce after reading the chain at the same moment.
    let nonce = crate::nonce::reserve(tx.wallet_id, job.chain_id, chain_nonce, None);

    let signer = match (|| -> AppResult<_> {
        let (nonce_bytes, ct) = wallet_store::key_material(tx.wallet_id)?;
        crate::wallet::load_signer(&nonce_bytes, &ct)
    })() {
        Ok(s) => s,
        Err(e) => {
            crate::nonce::release(tx.wallet_id, job.chain_id, nonce);
            fail(format!("load signer: {e}"));
            return Ok(());
        }
    };

    let signed = match sign_eip1559(
        &signer,
        SignParams {
            to: &tx_to,
            data_hex: &tx_data,
            value: value_u,
            gas_limit: gas,
            nonce,
            chain_id: job.chain_id as u64,
            max_fee: gas_price,
            tip,
        },
    ) {
        Ok(s) => s,
        Err(e) => {
            crate::nonce::release(tx.wallet_id, job.chain_id, nonce);
            fail(format!("sign: {e}"));
            return Ok(());
        }
    };

    let local_hash = match chain::signed_tx_hash(&signed) {
        Ok(hash) => hash,
        Err(e) => {
            crate::nonce::release(tx.wallet_id, job.chain_id, nonce);
            return Err(e);
        }
    };
    if let Err(e) = crate::db::with_conn(|conn| {
        persist_broadcast(conn, tx.id, &local_hash, nonce, &send_amount.to_string())
    }) {
        crate::nonce::release(tx.wallet_id, job.chain_id, nonce);
        fail(format!("broadcast cancelled before send: {e}"));
        return Ok(());
    }

    match chain::send_raw_transaction(&primary, &signed).await {
        Ok(hash) => {
            set_tx_status(tx.id, "confirming", Some(&hash), None, None);
            wallet_store::log_activity(
                "fund.broadcast",
                &format!("Fund tx #{} broadcast {hash}", tx.id),
                None,
                true,
            );
            Ok(()) // Next iteration polls without holding SIGNING.
        }
        Err(e) => {
            let e = chain::redact_urls_in(&e.to_string());
            if !definite_rejection(&e) {
                // A timeout or 429 does not prove the node dropped it — it may
                // already hold the tx. Poll the local hash; re-signing here is
                // what would send the amount twice.
                set_tx_status(tx.id, "confirming", Some(&local_hash), None, None);
                crate::logging::warn(
                    "fund",
                    &format!("Fund tx #{} send ambiguous, polling local hash: {e}", tx.id),
                );
                wallet_store::log_activity(
                    "fund.retry",
                    &format!(
                        "Fund tx #{} send ambiguous ({e}) — polling instead of re-sending",
                        tx.id
                    ),
                    None,
                    true,
                );
                return Ok(());
            }
            // Definite rejection: this nonce never entered a mempool.
            crate::nonce::release(tx.wallet_id, job.chain_id, nonce);
            // Keep the local hash for audit but mark failed.
            set_tx_status(
                tx.id,
                "failed",
                Some(&local_hash),
                Some(&format!("send: {e}")),
                None,
            );
            crate::logging::error("fund", &format!("Fund tx #{} send failed: {e}", tx.id));
            wallet_store::log_activity(
                "fund.failed",
                &format!("Fund tx #{} send failed: {e}", tx.id),
                None,
                false,
            );
            Ok(())
        }
    }
}

// Lost replies, malformed replies and nonce conflicts can follow acceptance
// of an earlier submission. Only release immediately on a clear rejection.
fn definite_rejection(message: &str) -> bool {
    let msg = message.to_ascii_lowercase();
    [
        "insufficient funds",
        "intrinsic gas too low",
        "exceeds block gas limit",
        "max fee per gas less than block base fee",
        "invalid sender",
        "invalid signature",
        "execution reverted",
    ].iter().any(|reason| msg.contains(*reason))
}

fn persist_broadcast(
    conn: &rusqlite::Connection, id: i64, hash: &str, nonce: u64, amount: &str,
) -> AppResult<()> {
    let changed = conn.execute(
        "UPDATE fund_txs SET status='broadcasting', tx_hash=?1, tx_nonce=?2,
            amount_wei=?3, updated_at=?4, error=NULL
         WHERE id=?5 AND status='signing' AND tx_hash IS NULL
           AND EXISTS(SELECT 1 FROM fund_jobs WHERE id=fund_txs.job_id AND status='running')",
        rusqlite::params![hash, nonce, amount, crate::db::now_ms(), id],
    )?;
    if changed != 1 {
        return Err(AppError::Other("fund transfer no longer eligible for broadcast".into()));
    }
    Ok(())
}

/// Receipt polling budget per tx: 2s apart, so ~5 minutes total. The counter
/// lives on the row because the runner re-enters the poll after every give-up.
const FUND_POLL_MAX_ATTEMPTS: i64 = 150;

/// Hand a fund tx's reserved nonce back — called when the receipt poll proves
/// the tx never entered any mempool. Mirrors mint's release_task_nonce.
pub(crate) fn release_fund_tx_nonce(tx_id: i64) {
    let row: Option<(i64, Option<i64>, i64)> = crate::db::with_conn(|conn| {
        Ok(conn
            .query_row(
                "SELECT t.wallet_id, t.tx_nonce, j.chain_id
                 FROM fund_txs t JOIN fund_jobs j ON j.id = t.job_id
                 WHERE t.id = ?1",
                [tx_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .ok())
    })
    .ok()
    .flatten();
    if let Some((wallet_id, Some(nonce), chain_id)) = row {
        crate::nonce::release(wallet_id, chain_id, nonce as u64);
        crate::logging::info(
            "fund",
            &format!("Fund tx #{tx_id}: released unused nonce {nonce}"),
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Probe {
    Absent,
    Unknown,
    Known,
}

impl Probe {
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Self::Known, _) | (_, Self::Known) => Self::Known,
            (Self::Absent, Self::Absent) => Self::Absent,
            _ => Self::Unknown,
        }
    }
}

async fn probe_endpoint(url: &str, hash: &str, chain_id: i64) -> AppResult<Probe> {
    check_chain(url, chain_id).await?;
    if chain::get_receipt(url, hash).await?.is_some() {
        return Ok(Probe::Known);
    }
    let response = chain::rpc_call(url, "eth_getTransactionByHash", serde_json::json!([hash])).await?;
    Ok(match response.get("result") {
        Some(serde_json::Value::Null) => Probe::Absent,
        Some(v) if v.get("hash").and_then(|h| h.as_str())
            .is_some_and(|h| h.eq_ignore_ascii_case(hash)) => Probe::Known,
        _ => Probe::Unknown,
    })
}

async fn tx_known_anywhere(hash: &str, chain_id: i64, endpoints: &[String]) -> Probe {
    let mut verdict = if endpoints.is_empty() { Probe::Unknown } else { Probe::Absent };
    for url in endpoints {
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(18),
            probe_endpoint(url, hash, chain_id),
        ).await;
        verdict = verdict.combine(match result {
            Ok(Ok(value)) => value,
            _ => Probe::Unknown,
        });
        if verdict == Probe::Known {
            break;
        }
    }
    verdict
}

async fn poll_receipt(tx_id: i64, hash: &str, chain_id: i64) -> AppResult<()> {
    let chains = chain::list_chains()?;
    let chain_row = match chains.into_iter().find(|c| c.chain_id == chain_id) {
        Some(c) => c,
        None => {
            return Err(AppError::NotFound(format!("chain {chain_id}")));
        }
    };
    set_tx_status(tx_id, "confirming", Some(hash), None, None);
    // Rotate across every endpoint the chain row lists: one dead provider must
    // not blind the poll (this used to be the single default URL only).
    let endpoints = chain::rpc_candidates(chain_id, &chain_row.rpc_url);
    let mut attempts: i64 = crate::db::with_conn(|conn| {
        let n: i64 = conn.query_row(
            "SELECT poll_attempts FROM fund_txs WHERE id=?1",
            [tx_id],
            |r| r.get(0),
        )?;
        Ok(n)
    })
    .unwrap_or(0);
    let mut cycle = 0usize;
    let mut consecutive_errs = 0u32;
    loop {
        if attempts >= FUND_POLL_MAX_ATTEMPTS {
            // Over budget. Adjudicate before ANY failure. First a receipt
            // sweep — a tx mined between cycles must be confirmed here, not
            // mis-described as "still in mempool". Then the mempool probe: a
            // tx still known to some node must NOT be marked failed — the
            // natural next step ("run the job again") would send the amount
            // twice. Require explicit absence from every endpoint.
            let mut verdict: Option<bool> = None;
            for url in &endpoints {
                if let Ok(Some(receipt)) = chain::get_receipt(url, hash).await {
                    let status = receipt
                        .get("status")
                        .and_then(|v| v.as_str())
                        .unwrap_or("0x1");
                    verdict = Some(status == "0x1");
                    break;
                }
            }
            if let Some(mined) = verdict {
                set_tx_status(
                    tx_id,
                    if mined { "confirmed" } else { "failed" },
                    Some(hash),
                    if mined {
                        None
                    } else {
                        Some("reverted on-chain (found by the final budget sweep)")
                    },
                    None,
                );
                wallet_store::log_activity(
                    "fund.settled",
                    &format!("Fund tx #{tx_id} settled at poll budget — found by final sweep"),
                    None,
                    mined,
                );
                return Ok(());
            }
            if tx_known_anywhere(hash, chain_id, &endpoints).await != Probe::Absent {
                let _ = crate::db::with_conn(|conn| {
                    conn.execute(
                        "UPDATE fund_txs SET poll_attempts=0, updated_at=?1 WHERE id=?2",
                        rusqlite::params![crate::db::now_ms(), tx_id],
                    )?;
                    Ok(())
                });
                crate::logging::warn(
                    "fund",
                    &format!("Fund tx #{tx_id}: {hash} pending or unverified — watching"),
                );
                set_tx_status(
                    tx_id,
                    "confirming",
                    Some(hash),
                    Some("pending or unverified after ~5m — watching for receipt"),
                    None,
                );
                return Ok(());
            }
            // Wait out propagation delays and require explicit null responses
            // from every configured endpoint before returning a reservation.
            release_fund_tx_nonce(tx_id);
            crate::logging::warn(
                "fund",
                &format!("Fund tx #{tx_id}: gave up polling {hash} after {attempts} attempts — absent everywhere"),
            );
            set_tx_status(
                tx_id,
                "failed",
                Some(hash),
                Some("no receipt after ~5m — tx is absent from every endpoint's mempool; verify the hash before re-running"),
                None,
            );
            return Ok(());
        }
        attempts += 1;
        let n = attempts;
        let _ = crate::db::with_conn(|conn| {
            conn.execute(
                "UPDATE fund_txs SET poll_attempts=?1, updated_at=?2 WHERE id=?3",
                rusqlite::params![n, crate::db::now_ms(), tx_id],
            )?;
            Ok(())
        });
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;

        let mut answered = false;
        for k in 0..endpoints.len() {
            let url = &endpoints[(cycle + k) % endpoints.len().max(1)];
            match chain::get_receipt(url, hash).await {
                Ok(Some(receipt)) => {
                    let status = receipt
                        .get("status")
                        .and_then(|s| s.as_str())
                        .unwrap_or("0x1");
                    if status == "0x1" {
                        set_tx_status(tx_id, "confirmed", Some(hash), None, None);
                        crate::logging::info("fund", &format!("Fund tx #{tx_id} confirmed {hash}"));
                        wallet_store::log_activity(
                            "fund.confirmed",
                            &format!("Fund tx #{} confirmed {hash}", tx_id),
                            None,
                            true,
                        );
                    } else {
                        set_tx_status(tx_id, "failed", Some(hash), Some("reverted on-chain"), None);
                        crate::logging::error(
                            "fund",
                            &format!("Fund tx #{tx_id} reverted {hash}"),
                        );
                        wallet_store::log_activity(
                            "fund.failed",
                            &format!("Fund tx #{} reverted {hash}", tx_id),
                            None,
                            false,
                        );
                    }
                    return Ok(());
                }
                Ok(None) => {
                    answered = true;
                    break; // reachable, no receipt yet
                }
                Err(_) => {}
            }
        }
        cycle = cycle.wrapping_add(1);
        if answered {
            consecutive_errs = 0;
        } else {
            consecutive_errs += 1;
            if consecutive_errs >= 15 {
                // Every endpoint failed for ~30s. Leave the row `confirming`
                // (never `failed`) so the runner re-polls — a false `failed`
                // on a live tx is how a manual re-run sends the funds twice.
                crate::logging::warn(
                    "fund",
                    &format!("Fund tx #{tx_id}: receipt RPCs unreachable, will re-poll"),
                );
                set_tx_status(
                    tx_id,
                    "confirming",
                    Some(hash),
                    Some("receipt RPCs unreachable — will re-poll"),
                    None,
                );
                return Ok(());
            }
        }
    }
}

fn next_transfer<'a>(status: &str, txs: &'a [FundTxRow]) -> Option<&'a FundTxRow> {
    let live = txs.iter().find(|t| matches!(t.status.as_str(), "broadcasting" | "confirming"));
    match status {
        "running" => live.or_else(|| txs.iter().find(|t| t.status == "pending")),
        "stopped" => live,
        _ => None,
    }
}

fn record_tx_error(tx: &FundTxRow, error: &AppError) -> AppResult<()> {
    let msg = chain::redact_urls_in(&format!("Fund tx #{} error: {error}", tx.id));
    crate::logging::error("fund", &msg);
    // The pre-send snapshot may be stale. Decide from the persisted hash in
    // the same write, and never overwrite a concurrent stop or settlement.
    crate::db::with_conn(|conn| {
        conn.execute(
            "UPDATE fund_txs SET status=CASE WHEN tx_hash IS NOT NULL OR ?1 THEN 'confirming'
                ELSE 'failed' END, error=?2, updated_at=?3
             WHERE id=?4 AND status IN ('pending','signing','broadcasting','confirming')",
            rusqlite::params![tx.tx_hash.is_some(), msg, crate::db::now_ms(), tx.id],
        )?;
        Ok(())
    })?;
    refresh_counts(tx.job_id);
    Ok(())
}

async fn run_job_loop(job_id: i64) -> AppResult<()> {
    loop {
        let job = get_job(job_id)?;
        let txs = list_job_txs(job_id)?;
        let Some(tx) = next_transfer(&job.status, &txs) else {
            if job.status == "running" {
                let finished = crate::db::with_conn(|conn| {
                    Ok(conn.execute(
                        "UPDATE fund_jobs SET status='done', updated_at=?1 WHERE id=?2 AND status='running'",
                        rusqlite::params![crate::db::now_ms(), job_id],
                    )? == 1)
                })?;
                if finished {
                    wallet_store::log_activity(
                        "fund.done", &format!("Fund job #{job_id} finished"), None, true,
                    );
                }
            }
            refresh_counts(job_id);
            return Ok(());
        };
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        if let Err(e) = process_one_tx(tx, &job).await {
            record_tx_error(tx, &e)?;
        }
    }
}

async fn token_meta(rpc: &str, token: &str) -> AppResult<(u8, String)> {
    // Never guess a transfer's scale when decimals() is unavailable.
    let d = erc20::decimals(rpc, token).await?;
    let s = erc20::symbol(rpc, token).await.unwrap_or_else(|_| "TOKEN".into());
    Ok((d, s))
}

/// Public helper for the UI: resolve decimals/symbol for a job asset on resume.
pub async fn asset_meta(chain_id: i64, asset: &str) -> AppResult<(u8, String)> {
    let chains = chain::list_chains()?;
    let row = chains
        .into_iter()
        .find(|c| c.chain_id == chain_id)
        .ok_or_else(|| AppError::NotFound(format!("chain {chain_id}")))?;
    let asset = asset.trim();
    if asset == "native" {
        return Ok((18, row.symbol));
    }
    if !is_valid_address(asset) {
        return Err(AppError::Invalid(
            "asset must be 'native' or a 0x token address".into(),
        ));
    }
    let primary = chain::rpc_candidates(chain_id, &row.rpc_url)
        .into_iter()
        .next()
        .unwrap_or_else(|| row.rpc_url.clone());
    check_chain(&primary, chain_id).await?;
    token_meta(&primary, asset).await
}

/// Compute per-transfer amounts using live balances (UI preview).
pub async fn preview(a: FundStartArgs) -> AppResult<FundPreview> {
    validate_args(&a)?;
    let chains = chain::list_chains()?;
    let chain_row = chains
        .into_iter()
        .find(|c| c.chain_id == a.chain_id)
        .ok_or_else(|| AppError::NotFound(format!("chain {}", a.chain_id)))?;
    let primary = chain::rpc_candidates(a.chain_id, &chain_row.rpc_url)
        .into_iter()
        .next()
        .unwrap_or_else(|| chain_row.rpc_url.clone());
    check_chain(&primary, a.chain_id).await?;
    let is_native = a.asset.trim() == "native";
    let (decimals, symbol) = if is_native {
        (18u8, chain_row.symbol.clone())
    } else {
        token_meta(&primary, a.asset.trim()).await?
    };
    let configured = parse_u256(&a.amount_wei)?;
    let is_disperse = a.mode == "disperse";
    let anchor = wallet_store::get_wallet(a.anchor_wallet_id)?;

    let gas_price = chain::gas_price(&primary).await.unwrap_or(1_000_000_000);
    let est_gas: u64 = if is_native { 21_000 } else { 65_000 };
    let gas_cost = U256::from(est_gas) * U256::from(gas_price.saturating_mul(110) / 100);

    let mut rows = Vec::new();
    let mut total = U256::ZERO;
    let mut warnings = Vec::new();

    for peer_id in &a.peer_wallet_ids {
        let peer = wallet_store::get_wallet(*peer_id)?;
        let (from, to, sender_addr, dest_addr) = if is_disperse {
            (
                anchor.address.clone(),
                peer.address.clone(),
                anchor.address.clone(),
                peer.address.clone(),
            )
        } else {
            (
                peer.address.clone(),
                anchor.address.clone(),
                peer.address.clone(),
                anchor.address.clone(),
            )
        };

        let (sender_native, sender_token_bal, dest_token_bal) = balances(
            &primary, a.asset.trim(), &sender_addr, &dest_addr,
            is_disperse && a.amount_mode == "target",
        ).await?;

        let res = calc_send_wei(
            &a.amount_mode,
            &a.mode,
            configured,
            sender_token_bal,
            dest_token_bal,
            gas_cost,
            is_native,
        );
        match res {
            Ok(send) => {
                total += send;
                rows.push(FundPreviewRow {
                    wallet_id: *peer_id,
                    from_address: from,
                    to_address: to,
                    balance_wei: sender_token_bal.to_string(),
                    send_wei: send.to_string(),
                    skip_reason: None,
                });
            }
            Err(reason) => {
                rows.push(FundPreviewRow {
                    wallet_id: *peer_id,
                    from_address: from,
                    to_address: to,
                    balance_wei: sender_token_bal.to_string(),
                    send_wei: "0".into(),
                    skip_reason: Some(reason.to_string()),
                });
            }
        }

        // Each source must hold enough native for gas (ERC-20 consolidate
        // sources, or any native fixed send that only barely covers amount).
        if sender_native < gas_cost {
            warnings.push(format!(
                "source {} may lack native balance for gas",
                short_addr(&sender_addr)
            ));
        }
    }

    if rows.iter().all(|r| r.skip_reason.is_some()) {
        warnings.push("every transfer would be skipped".into());
    }
    if is_disperse && is_native {
        let need = total + gas_cost * U256::from(a.peer_wallet_ids.len() as u64);
        let anchor_bal = native_balance(&primary, &anchor.address).await?;
        if anchor_bal < need {
            warnings.push("source balance may not cover total + gas".into());
        }
    }
    warnings.dedup();

    Ok(FundPreview {
        rows,
        total_send_wei: total.to_string(),
        is_native,
        decimals,
        symbol,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// Shared with `mint::tests`/e2e — one lock for the process-global DB/vault.
    fn serial_guard() -> std::sync::MutexGuard<'static, ()> {
        crate::db::test_support::serial_guard()
    }

    fn fresh_db(tag: &str) {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("aegis_fund_{tag}_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = crate::db::init(&dir.join("f.db"));
        let _ = crate::db::with_conn(|conn| {
            conn.execute("DELETE FROM fund_txs", [])?;
            conn.execute("DELETE FROM fund_jobs", [])?;
            Ok(())
        });
    }

    fn ensure_unlocked() {
        if crate::vault::is_unlocked().unwrap_or(false) {
            return;
        }
        for pass in ["test-pass-123", "correct-horse-1", "aegis-e2e-pass"] {
            if crate::vault::unlock_or_create(pass).is_ok() {
                return;
            }
        }
        panic!("could not unlock vault for fund tests");
    }

    fn ensure_wallet(label: &str) -> i64 {
        if let Ok(list) = crate::wallet_store::list_wallets() {
            if let Some(w) = list.into_iter().find(|w| w.label == label) {
                return w.id;
            }
        }
        match crate::wallet_store::create_wallet(label, None) {
            Ok(w) => w.id,
            Err(_) => crate::wallet_store::list_wallets()
                .unwrap()
                .into_iter()
                .next()
                .expect("wallet")
                .id,
        }
    }

    #[test]
    fn malformed_native_balance_is_not_zero() {
        for value in ["", "0x", "123", "0xgg", "0x0x0", "0x1_2"] {
            assert!(parse_native_balance(value).is_err());
        }
        assert_eq!(parse_native_balance("0x0").unwrap(), U256::ZERO);
    }

    #[test]
    fn ambiguous_send_keeps_nonce_reserved() {
        for error in [
            "error sending request", "HTTP 500", "already known", "nonce too low",
            "missing tx hash", "ambiguous broadcast: RPC transaction hash mismatch",
        ] {
            assert!(!definite_rejection(error));
        }
        assert!(definite_rejection("RPC: insufficient funds"));
    }

    #[test]
    fn incomplete_probes_never_establish_absence() {
        use Probe::*;
        assert_eq!(Absent.combine(Absent), Absent);
        assert_eq!(Absent.combine(Unknown).combine(Absent), Unknown);
        assert_eq!(Unknown.combine(Known), Known);
        assert_eq!(Known.combine(Unknown), Known);
    }

    #[test]
    fn broadcast_requires_single_live_claim_and_persists_nonce_with_hash() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE fund_jobs(id, status);
             CREATE TABLE fund_txs(id, job_id, status, tx_hash, tx_nonce, amount_wei, updated_at, error);
             INSERT INTO fund_jobs VALUES(1,'stopped');
             INSERT INTO fund_txs(id,job_id,status) VALUES(2,1,'signing');",
        ).unwrap();
        assert!(persist_broadcast(&conn, 2, "first", 3, "50").is_err());
        conn.execute("UPDATE fund_jobs SET status='running'", []).unwrap();
        persist_broadcast(&conn, 2, "first", 3, "50").unwrap();
        assert!(persist_broadcast(&conn, 2, "second", 4, "100").is_err());
        let saved: bool = conn.query_row(
            "SELECT status='broadcasting' AND tx_hash='first' AND tx_nonce=3 AND amount_wei='50'
             FROM fund_txs", [], |r| r.get(0),
        ).unwrap();
        assert!(saved);
    }

    #[test]
    fn calc_fixed_requires_balance() {
        let amt = U256::from(1_000_000u64);
        assert_eq!(
            calc_send_wei("fixed", "disperse", amt, amt, U256::ZERO, U256::ZERO, true),
            Ok(amt)
        );
        assert!(calc_send_wei(
            "fixed",
            "disperse",
            amt,
            U256::ZERO,
            U256::ZERO,
            U256::ZERO,
            true
        )
        .is_err());
        assert!(calc_send_wei(
            "fixed",
            "disperse",
            U256::ZERO,
            amt,
            U256::ZERO,
            U256::ZERO,
            true
        )
        .is_err());
    }

    #[test]
    fn calc_target_disperse_fills_gap() {
        let target = U256::from(100u64);
        // dest has 40 → send 60
        assert_eq!(
            calc_send_wei("target", "disperse", target, U256::from(1000u64), U256::from(40u64), U256::ZERO, true),
            Ok(U256::from(60u64))
        );
        // already at/above target
        assert!(calc_send_wei(
            "target",
            "disperse",
            target,
            U256::from(1000u64),
            target,
            U256::ZERO,
            true
        )
        .is_err());
        assert!(calc_send_wei(
            "target",
            "disperse",
            target,
            U256::from(1000u64),
            U256::from(200u64),
            U256::ZERO,
            true
        )
        .is_err());
        // sender too poor
        assert!(calc_send_wei(
            "target",
            "disperse",
            target,
            U256::from(10u64),
            U256::ZERO,
            U256::ZERO,
            true
        )
        .is_err());
    }

    #[test]
    fn calc_target_consolidate_native_subtracts_gas() {
        let target = U256::from(100u64);
        let bal = U256::from(1000u64);
        let gas = U256::from(300u64);
        // native: leave target + gas behind
        assert_eq!(
            calc_send_wei("target", "consolidate", target, bal, U256::ZERO, gas, true),
            Ok(U256::from(600u64))
        );
        // erc20: gas is paid in native, token fully swept above target
        assert_eq!(
            calc_send_wei("target", "consolidate", target, bal, U256::ZERO, gas, false),
            Ok(U256::from(900u64))
        );
        // at target → skip
        assert!(calc_send_wei(
            "target",
            "consolidate",
            target,
            target,
            U256::ZERO,
            gas,
            true
        )
        .is_err());
        // dust after gas
        assert!(calc_send_wei(
            "target",
            "consolidate",
            target,
            U256::from(150u64),
            U256::ZERO,
            gas,
            true
        )
        .is_err());
    }

    #[test]
    fn validation_rejects_bad_args() {
        let _serial = serial_guard();
        fresh_db("val");
        ensure_unlocked();
        let a = ensure_wallet("fund-val-a");
        let b = ensure_wallet("fund-val-b");
        let base = crate::chain::list_chains()
            .unwrap()
            .into_iter()
            .find(|c| c.chain_id == 8453)
            .unwrap()
            .chain_id;

        let ok = FundStartArgs {
            mode: "disperse".into(),
            amount_mode: "fixed".into(),
            asset: "native".into(),
            chain_id: base,
            amount_wei: "1000".into(),
            anchor_wallet_id: a,
            peer_wallet_ids: vec![b],
        };
        assert!(create_job(ok.clone()).is_ok());

        // empty peers
        assert!(create_job(FundStartArgs {
            peer_wallet_ids: vec![],
            ..ok.clone()
        })
        .is_err());
        // anchor in peers
        assert!(create_job(FundStartArgs {
            peer_wallet_ids: vec![a, b],
            ..ok.clone()
        })
        .is_err());
        // bad mode
        assert!(create_job(FundStartArgs {
            mode: "nope".into(),
            ..ok.clone()
        })
        .is_err());
        // bad asset
        assert!(create_job(FundStartArgs {
            asset: "0x123".into(),
            ..ok.clone()
        })
        .is_err());
        // zero fixed amount
        assert!(create_job(FundStartArgs {
            amount_wei: "0".into(),
            ..ok.clone()
        })
        .is_err());
        // unknown chain
        assert!(create_job(FundStartArgs {
            chain_id: 999_999_999,
            ..ok.clone()
        })
        .is_err());
        // unknown wallet
        assert!(create_job(FundStartArgs {
            peer_wallet_ids: vec![999_999],
            ..ok.clone()
        })
        .is_err());
        // duplicate peer
        assert!(create_job(FundStartArgs {
            peer_wallet_ids: vec![b, b],
            ..ok.clone()
        })
        .is_err());
    }

    #[test]
    fn multi_peer_consolidate_signs_each_peer() {
        let _serial = serial_guard();
        fresh_db("mcons");
        ensure_unlocked();
        let anchor = ensure_wallet("fund-mcons-anchor");
        let p1 = ensure_wallet("fund-mcons-p1");
        let p2 = ensure_wallet("fund-mcons-p2");
        let base = crate::chain::list_chains()
            .unwrap()
            .into_iter()
            .find(|c| c.chain_id == 8453)
            .unwrap()
            .chain_id;

        let job = create_job(FundStartArgs {
            mode: "consolidate".into(),
            amount_mode: "target".into(),
            asset: "native".into(),
            chain_id: base,
            amount_wei: "1000000000000000000".into(),
            anchor_wallet_id: anchor,
            peer_wallet_ids: vec![p1, p2],
        })
        .unwrap();
        let txs = list_job_txs(job.id).unwrap();
        assert_eq!(txs.len(), 2);
        let anchor_addr = crate::wallet_store::get_wallet(anchor).unwrap().address;
        let p1_addr = crate::wallet_store::get_wallet(p1).unwrap().address;
        let p2_addr = crate::wallet_store::get_wallet(p2).unwrap().address;
        // each peer → anchor, signed by that peer (not the anchor)
        assert_eq!(txs[0].from_address, p1_addr);
        assert_eq!(txs[0].to_address, anchor_addr);
        assert_eq!(txs[0].wallet_id, p1);
        assert_eq!(txs[1].from_address, p2_addr);
        assert_eq!(txs[1].to_address, anchor_addr);
        assert_eq!(txs[1].wallet_id, p2);
        assert!(txs.iter().all(|t| t.kind == "consolidate"));
        // target mode leaves amount 0 until runner calc
        assert!(txs.iter().all(|t| t.amount_wei == "0"));
        let _ = stop_job(job.id);
    }

    #[test]
    fn fixed_disperse_persists_amount_before_broadcast() {
        let _serial = serial_guard();
        fresh_db("fxam");
        ensure_unlocked();
        let a = ensure_wallet("fund-fxam-a");
        let b = ensure_wallet("fund-fxam-b");
        let base = crate::chain::list_chains()
            .unwrap()
            .into_iter()
            .find(|c| c.chain_id == 8453)
            .unwrap()
            .chain_id;
        let job = create_job(FundStartArgs {
            mode: "disperse".into(),
            amount_mode: "fixed".into(),
            asset: "native".into(),
            chain_id: base,
            amount_wei: "555000".into(),
            anchor_wallet_id: a,
            peer_wallet_ids: vec![b],
        })
        .unwrap();
        let txs = list_job_txs(job.id).unwrap();
        assert_eq!(txs.len(), 1);
        assert_eq!(txs[0].amount_wei, "555000");
        let _ = stop_job(job.id);
    }

    #[test]
    fn fixed_native_requires_amount_plus_gas() {
        // pure math: fixed native must fail when balance covers amount but not gas
        assert_eq!(
            calc_send_wei("fixed", "disperse", U256::from(100u64), U256::from(100u64), U256::ZERO, U256::from(1u64), true),
            Err("insufficient for amount + gas")
        );
        assert_eq!(
            calc_send_wei("fixed", "disperse", U256::from(100u64), U256::from(101u64), U256::ZERO, U256::from(1u64), true),
            Ok(U256::from(100u64))
        );
        // ERC-20 fixed ignores native gas in the token balance check
        assert_eq!(
            calc_send_wei("fixed", "disperse", U256::from(100u64), U256::from(100u64), U256::ZERO, U256::from(999u64), false),
            Ok(U256::from(100u64))
        );
    }

    #[test]
    fn create_job_writes_rows_and_stop_skips_pending() {
        let _serial = serial_guard();
        fresh_db("life");
        ensure_unlocked();
        let a = ensure_wallet("fund-life-a");
        let b = ensure_wallet("fund-life-b");
        let c = ensure_wallet("fund-life-c");
        let base = crate::chain::list_chains()
            .unwrap()
            .into_iter()
            .find(|c| c.chain_id == 8453)
            .unwrap()
            .chain_id;

        let job = create_job(FundStartArgs {
            mode: "disperse".into(),
            amount_mode: "fixed".into(),
            asset: "native".into(),
            chain_id: base,
            amount_wei: "12345".into(),
            anchor_wallet_id: a,
            peer_wallet_ids: vec![b, c],
        })
        .unwrap();
        assert_eq!(job.status, "running");
        assert_eq!(job.total_count, 2);
        assert_eq!(job.peer_wallet_ids, vec![b, c]);

        let txs = list_job_txs(job.id).unwrap();
        assert_eq!(txs.len(), 2);
        assert!(txs.iter().all(|t| t.status == "pending"));
        assert!(txs.iter().all(|t| t.kind == "disperse"));
        // disperse: from anchor → to peer, signed by anchor
        let anchor_addr = crate::wallet_store::get_wallet(a).unwrap().address;
        assert!(txs.iter().all(|t| t.from_address == anchor_addr));
        assert!(
            txs.iter().all(|t| t.wallet_id == a),
            "disperse must be signed by anchor wallet, not peer"
        );

        // active_job sees it
        let active = active_job().unwrap();
        assert!(active.is_some());
        assert_eq!(active.unwrap().id, job.id);

        // stop marks pending skipped
        let stopped = stop_job(job.id).unwrap();
        assert_eq!(stopped.status, "stopped");
        let txs = list_job_txs(job.id).unwrap();
        assert!(txs.iter().all(|t| t.status == "skipped"));
        assert!(active_job().unwrap().is_none());
        // cannot stop again
        assert!(stop_job(job.id).is_err());
    }

    #[test]
    fn consolidate_direction_flips_from_to() {
        let _serial = serial_guard();
        fresh_db("cons");
        ensure_unlocked();
        let anchor = ensure_wallet("fund-cons-anchor");
        let peer = ensure_wallet("fund-cons-peer");
        let base = crate::chain::list_chains()
            .unwrap()
            .into_iter()
            .find(|c| c.chain_id == 8453)
            .unwrap()
            .chain_id;

        let job = create_job(FundStartArgs {
            mode: "consolidate".into(),
            amount_mode: "target".into(),
            asset: "native".into(),
            chain_id: base,
            amount_wei: "1000000000000000000".into(),
            anchor_wallet_id: anchor,
            peer_wallet_ids: vec![peer],
        })
        .unwrap();
        let txs = list_job_txs(job.id).unwrap();
        assert_eq!(txs.len(), 1);
        let anchor_addr = crate::wallet_store::get_wallet(anchor).unwrap().address;
        let peer_addr = crate::wallet_store::get_wallet(peer).unwrap().address;
        assert_eq!(txs[0].from_address, peer_addr);
        assert_eq!(txs[0].to_address, anchor_addr);
        assert_eq!(txs[0].kind, "consolidate");
        assert_eq!(txs[0].wallet_id, peer, "peer signs the consolidate send");
    }

    fn recovery_fixture() -> FundStartArgs {
        FundStartArgs {
            mode: "disperse".into(),
            amount_mode: "fixed".into(),
            asset: "native".into(),
            chain_id: 8453,
            amount_wei: "1".into(),
            anchor_wallet_id: ensure_wallet("fund-recovery-a"),
            peer_wallet_ids: vec![ensure_wallet("fund-recovery-b"), ensure_wallet("fund-recovery-c")],
        }
    }

    #[test]
    fn stopped_job_settles_without_restarting_pending_transfers() {
        let _serial = serial_guard();
        fresh_db("settle");
        ensure_unlocked();
        let pending = create_job(recovery_fixture()).unwrap();
        let settling = create_job(recovery_fixture()).unwrap();
        let rows = list_job_txs(settling.id).unwrap();
        let live = rows[1].id;
        set_tx_status(live, "broadcasting", Some("0xabc"), None, None);
        let stopped = stop_job(settling.id).unwrap();
        let rows = list_job_txs(settling.id).unwrap();
        assert_eq!(rows[0].status, "skipped");
        assert!(next_transfer("stopped", &list_job_txs(pending.id).unwrap()).is_none());
        assert_eq!(next_transfer(&stopped.status, &rows).unwrap().id, live);
        assert_eq!(recoverable_jobs().unwrap(), vec![settling.id, pending.id]);
        assert_eq!(active_job().unwrap().unwrap().id, pending.id);
        assert!(start(recovery_fixture()).is_err());
        stop_job(pending.id).unwrap();
        assert_eq!(active_job().unwrap().unwrap().id, settling.id);

        // A missing chain fails before any network I/O. Receipt lookup must
        // still run while another job owns the signing mutex.
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let mut missing = stopped;
        missing.chain_id = -1;
        let err = rt.block_on(async {
            let _signer = SIGNING.lock().await;
            tokio::time::timeout(std::time::Duration::from_secs(1), process_one_tx(&rows[1], &missing))
                .await.unwrap().unwrap_err()
        });
        assert!(matches!(err, AppError::NotFound(_)));
        record_tx_error(&rows[1], &err).unwrap();
        let resumed = list_job_txs(settling.id).unwrap();
        assert_eq!(next_transfer("stopped", &resumed).unwrap().status, "confirming");
        set_tx_status(live, "confirmed", None, None, None);
        rt.block_on(run_job_loop(settling.id)).unwrap();
        let finished = get_job(settling.id).unwrap();
        assert_eq!(finished.status, "stopped");
        assert_eq!(finished.success_count, 1);
        assert!(recoverable_jobs().unwrap().is_empty());
        assert!(active_job().unwrap().is_none());
    }

    #[test]
    fn runner_guards_exclude_duplicates_without_blocking_other_jobs() {
        let first = try_claim_runner(-1).unwrap();
        assert!(try_claim_runner(-1).is_none());
        let second = try_claim_runner(-2).unwrap();
        assert!(try_claim_runner(-1).is_none());
        drop(first);
        assert!(try_claim_runner(-1).is_some());
        assert!(try_claim_runner(-2).is_none());
        drop(second);
    }

    #[test]
    fn error_after_hash_persistence_keeps_polling_and_redacts_credentials() {
        let _serial = serial_guard();
        fresh_db("latehash");
        ensure_unlocked();
        let job = create_job(recovery_fixture()).unwrap();
        let snapshot = list_job_txs(job.id).unwrap();
        set_tx_status(snapshot[0].id, "signing", None, None, None);
        crate::db::with_conn(|conn| persist_broadcast(conn, snapshot[0].id, "0xabc", 7, "1")).unwrap();
        let err = AppError::Rpc("timeout https://user:maskedpass@rpc.invalid/pathkey?q=querykey".into());
        record_tx_error(&snapshot[0], &err).unwrap();
        record_tx_error(&snapshot[1], &err).unwrap();
        let rows = list_job_txs(job.id).unwrap();
        assert_eq!(rows[0].tx_hash.as_deref(), Some("0xabc"));
        assert_eq!(rows[0].status, "confirming");
        assert_eq!(rows[1].status, "failed");
        runner_error(job.id, &err);
        let activity: String = crate::db::with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT summary FROM activity WHERE kind='fund.error' ORDER BY id DESC LIMIT 1",
                [], |r| r.get(0),
            )?)
        }).unwrap();
        for msg in [rows[0].error.as_deref().unwrap(), rows[1].error.as_deref().unwrap(), &activity] {
            assert!(msg.contains("https://rpc.invalid/..."));
            assert!(!msg.contains("maskedpass") && !msg.contains("pathkey") && !msg.contains("querykey"));
        }
        set_tx_status(snapshot[0].id, "confirmed", None, None, None);
        record_tx_error(&snapshot[0], &err).unwrap();
        assert_eq!(list_job_txs(job.id).unwrap()[0].status, "confirmed");
        stop_job(job.id).unwrap();
    }

    #[test]
    fn recover_marks_signing_failed() {
        let _serial = serial_guard();
        fresh_db("rec");
        ensure_unlocked();
        let a = ensure_wallet("fund-rec-a");
        let b = ensure_wallet("fund-rec-b");
        let base = crate::chain::list_chains()
            .unwrap()
            .into_iter()
            .find(|c| c.chain_id == 8453)
            .unwrap()
            .chain_id;
        let job = create_job(FundStartArgs {
            mode: "disperse".into(),
            amount_mode: "fixed".into(),
            asset: "native".into(),
            chain_id: base,
            amount_wei: "1".into(),
            anchor_wallet_id: a,
            peer_wallet_ids: vec![b],
        })
        .unwrap();
        let tx = list_job_txs(job.id).unwrap().remove(0);
        // simulate crash mid-sign
        set_tx_status(tx.id, "signing", None, None, None);
        recover_stale();
        let after = list_job_txs(job.id).unwrap().remove(0);
        assert_eq!(after.status, "failed");
        assert!(after.error.as_deref().unwrap().contains("interrupted"));
        set_tx_status(tx.id, "signing", Some("0xabc"), None, None);
        recover_stale();
        let resumed = list_job_txs(job.id).unwrap().remove(0);
        assert_eq!(resumed.status, "confirming");
        assert_eq!(resumed.tx_hash.as_deref(), Some("0xabc"));
        // runner respawn may flip job — force-stop leftover running jobs for hygiene
        let _ = crate::db::with_conn(|conn| {
            conn.execute("UPDATE fund_jobs SET status = 'done'", [])?;
            conn.execute("UPDATE fund_txs SET status = 'skipped'", [])?;
            Ok(())
        });
    }
}
