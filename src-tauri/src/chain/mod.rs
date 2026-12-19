use crate::error::{AppError, AppResult};
use crate::wallet_store;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use std::sync::OnceLock;

pub mod eligibility;
pub mod erc20;
pub mod nft;

#[derive(Serialize, Deserialize, Clone)]
pub struct ChainRow {
    pub id: i64,
    pub name: String,
    pub chain_id: i64,
    pub rpc_url: String,
    pub symbol: String,
    pub explorer: Option<String>,
    pub enabled: i64,
}

#[derive(Deserialize)]
pub struct ChainInput {
    pub id: Option<i64>,
    pub name: String,
    pub chain_id: i64,
    pub rpc_url: String,
    pub symbol: String,
    pub explorer: Option<String>,
    pub enabled: Option<bool>,
}

#[derive(Serialize)]
pub struct RpcTestResult {
    pub ok: bool,
    pub chain_id_returned: Option<i64>,
    pub block_number: Option<u64>,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
    /// Whether this endpoint supports `eth_call` (contract interaction).
    /// Free gateways like Cloudflare sometimes fail this — indicates the
    /// endpoint will break on mint tasks.
    pub eth_call_ok: Option<bool>,
}

pub fn list_chains() -> AppResult<Vec<ChainRow>> {
    crate::db::with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, name, chain_id, rpc_url, symbol, explorer, enabled
             FROM chains ORDER BY enabled DESC, name",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ChainRow {
                id: r.get(0)?,
                name: r.get(1)?,
                chain_id: r.get(2)?,
                rpc_url: r.get(3)?,
                symbol: r.get(4)?,
                explorer: r.get(5)?,
                enabled: r.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    })
}

pub fn upsert_chain(c: &ChainInput) -> AppResult<ChainRow> {
    if c.name.trim().is_empty() {
        return Err(AppError::Invalid("chain name required".into()));
    }
    if !c.rpc_url.starts_with("http://") && !c.rpc_url.starts_with("https://") {
        return Err(AppError::Invalid("rpc_url must be http(s)".into()));
    }
    if c.chain_id <= 0 {
        return Err(AppError::Invalid("chain_id must be positive".into()));
    }
    let enabled = c.enabled.unwrap_or(true) as i64;
    crate::db::with_conn(|conn| {
        if let Some(id) = c.id {
            let n = conn.execute(
                "UPDATE chains SET name=?1, chain_id=?2, rpc_url=?3, symbol=?4, explorer=?5, enabled=?6 WHERE id=?7",
                rusqlite::params![c.name.trim(), c.chain_id, c.rpc_url.trim(), c.symbol.trim(), c.explorer, enabled, id],
            )?;
            if n == 0 {
                return Err(AppError::NotFound(format!("chain {id}")));
            }
        } else {
            // Insert; if chain_id already exists, update that row instead of
            // failing on UNIQUE(chain_id) — friendlier "add/edit by chain id".
            let n = conn.execute(
                "INSERT INTO chains(name, chain_id, rpc_url, symbol, explorer, enabled)
                 VALUES (?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(chain_id) DO UPDATE SET
                   name=excluded.name,
                   rpc_url=excluded.rpc_url,
                   symbol=excluded.symbol,
                   explorer=excluded.explorer,
                   enabled=excluded.enabled",
                rusqlite::params![c.name.trim(), c.chain_id, c.rpc_url.trim(), c.symbol.trim(), c.explorer, enabled],
            )?;
            let _ = n;
        }
        Ok(())
    })?;
    wallet_store::log_activity(
        "chain.upsert",
        &format!("Saved chain {} ({})", c.name, c.chain_id),
        None,
        true,
    );
    list_chains()?
        .into_iter()
        .find(|x| x.chain_id == c.chain_id)
        .ok_or_else(|| AppError::NotFound("chain".into()))
}

pub fn delete_chain(id: i64) -> AppResult<()> {
    let n = crate::db::with_conn(|conn| {
        Ok(conn.execute("DELETE FROM chains WHERE id = ?1", [id])?)
    })?;
    if n == 0 {
        return Err(AppError::NotFound(format!("chain {id}")));
    }
    wallet_store::log_activity("chain.delete", &format!("Deleted chain #{id}"), None, true);
    Ok(())
}

#[derive(Serialize, Clone)]
pub struct RpcEndpointRow {
    pub id: i64,
    pub chain_id: i64,
    pub url: String,
    pub label: String,
    pub sort: i64,
    pub enabled: bool,
    pub last_ok: Option<bool>,
    pub last_latency_ms: Option<i64>,
    pub last_probe_at: Option<i64>,
}

fn validate_rpc_url(url: &str) -> AppResult<String> {
    let url = url.trim();
    if url.is_empty() {
        return Err(AppError::Invalid("RPC URL required".into()));
    }
    if url.len() > 2048 {
        return Err(AppError::Invalid("RPC URL too long".into()));
    }
    if url.chars().any(|c| c.is_whitespace()) {
        return Err(AppError::Invalid("RPC URL must not contain spaces".into()));
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(AppError::Invalid("RPC URL must be http(s)".into()));
    }
    Ok(url.to_string())
}

pub fn list_rpc_endpoints(chain_id: Option<i64>) -> AppResult<Vec<RpcEndpointRow>> {
    crate::db::with_conn(|conn| {
        let sql = if chain_id.is_some() {
            "SELECT id, chain_id, url, label, sort, enabled, last_ok, last_latency_ms, last_probe_at
             FROM rpc_endpoints WHERE chain_id = ?1 ORDER BY sort, id"
        } else {
            "SELECT id, chain_id, url, label, sort, enabled, last_ok, last_latency_ms, last_probe_at
             FROM rpc_endpoints ORDER BY chain_id, sort, id"
        };
        let mut stmt = conn.prepare(sql)?;
        let mut out = Vec::new();
        let mut rows = match chain_id {
            Some(id) => stmt.query([id])?,
            None => stmt.query([])?,
        };
        while let Some(r) = rows.next()? {
            out.push(RpcEndpointRow {
                id: r.get(0)?,
                chain_id: r.get(1)?,
                url: r.get(2)?,
                label: r.get(3)?,
                sort: r.get(4)?,
                enabled: r.get::<_, i64>(5)? != 0,
                last_ok: r.get::<_, Option<i64>>(6)?.map(|v| v != 0),
                last_latency_ms: r.get(7)?,
                last_probe_at: r.get(8)?,
            });
        }
        Ok(out)
    })
}

pub fn add_rpc_endpoint(chain_id: i64, url: &str, label: &str) -> AppResult<RpcEndpointRow> {
    if chain_id <= 0 {
        return Err(AppError::Invalid("chain_id must be positive".into()));
    }
    let url = validate_rpc_url(url)?;
    let label: String = label.trim().chars().take(64).collect();
    let id = crate::db::with_conn(|conn| {
        let sort: i64 = conn.query_row(
            "SELECT COALESCE(MAX(sort), -1) + 1 FROM rpc_endpoints WHERE chain_id = ?1",
            [chain_id],
            |r| r.get(0),
        )?;
        conn.execute(
            "INSERT INTO rpc_endpoints(chain_id, url, label, sort, enabled)
             VALUES (?1,?2,?3,?4,1)
             ON CONFLICT(chain_id, url) DO UPDATE SET
               label = excluded.label, enabled = 1",
            rusqlite::params![chain_id, url, label, sort],
        )?;
        let id: i64 = conn.query_row(
            "SELECT id FROM rpc_endpoints WHERE chain_id = ?1 AND url = ?2",
            rusqlite::params![chain_id, url],
            |r| r.get(0),
        )?;
        Ok(id)
    })?;
    wallet_store::log_activity(
        "rpc.endpoint.add",
        &format!("Added RPC endpoint for chain {chain_id}"),
        None,
        true,
    );
    list_rpc_endpoints(Some(chain_id))?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| AppError::NotFound("rpc endpoint".into()))
}

pub fn delete_rpc_endpoint(id: i64) -> AppResult<()> {
    let n = crate::db::with_conn(|conn| {
        Ok(conn.execute("DELETE FROM rpc_endpoints WHERE id = ?1", [id])?)
    })?;
    if n == 0 {
        return Err(AppError::NotFound(format!("rpc endpoint {id}")));
    }
    wallet_store::log_activity("rpc.endpoint.delete", &format!("Deleted RPC endpoint #{id}"), None, true);
    Ok(())
}

pub fn set_rpc_endpoint_enabled(id: i64, enabled: bool) -> AppResult<()> {
    let n = crate::db::with_conn(|conn| {
        Ok(conn.execute(
            "UPDATE rpc_endpoints SET enabled = ?1 WHERE id = ?2",
            rusqlite::params![enabled as i64, id],
        )?)
    })?;
    if n == 0 {
        return Err(AppError::NotFound(format!("rpc endpoint {id}")));
    }
    Ok(())
}

pub fn record_rpc_probe(id: i64, ok: bool, latency_ms: u64) -> AppResult<()> {
    crate::db::with_conn(|conn| {
        conn.execute(
            "UPDATE rpc_endpoints
             SET last_ok = ?1, last_latency_ms = ?2, last_probe_at = ?3
             WHERE id = ?4",
            rusqlite::params![ok as i64, latency_ms as i64, crate::db::now_ms(), id],
        )?;
        Ok(())
    })
}

fn rpc_key_provider(template: &str) -> Option<(&'static str, reqwest::Url)> {
    let url = reqwest::Url::parse(template).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty() || url.password().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    // A substitution must never change the authority, including the host.
    let probe = reqwest::Url::parse(&template.replace("{key}", "probe")).ok()?;
    if url.origin() != probe.origin() {
        return None;
    }
    let host = url.host_str()?;
    let matches_domain = |domain: &str| {
        host == domain || host.strip_suffix(domain).is_some_and(|s| s.ends_with('.'))
    };
    let provider = if matches_domain("alchemy.com") {
        "alchemy"
    } else if matches_domain("ankr.com") {
        "ankr"
    } else if matches_domain("infura.io") {
        "infura"
    } else {
        "custom"
    };
    if provider != "custom" && url.scheme() != "https" {
        return None;
    }
    Some((provider, url))
}

/// Expand only keys belonging to the template's provider or custom origin.
pub fn expand_rpc_url(url: &str) -> Vec<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if !trimmed.contains("{key}") {
        return vec![trimmed.to_string()];
    }
    let Some((provider, url)) = rpc_key_provider(trimmed) else {
        return Vec::new();
    };
    let keys = crate::credentials::matching_keys(provider, (provider == "custom").then_some(&url));
    keys.into_iter()
        .map(|k| trimmed.replace("{key}", &k))
        .collect()
}

/// Velox provider endpoint templates per chain ID (`(provider, template_url)`).
pub fn provider_rpc_templates(chain_id: i64) -> Vec<(&'static str, &'static str)> {
    match chain_id {
        1 => vec![
            ("alchemy", "https://eth-mainnet.g.alchemy.com/v2/{key}"),
            ("ankr", "https://rpc.ankr.com/eth/{key}"),
            ("infura", "https://mainnet.infura.io/v3/{key}"),
        ],
        8453 => vec![
            ("alchemy", "https://base-mainnet.g.alchemy.com/v2/{key}"),
            ("ankr", "https://rpc.ankr.com/base/{key}"),
            ("infura", "https://base-mainnet.infura.io/v3/{key}"),
        ],
        4663 => vec![
            ("alchemy", "https://robinhood-mainnet.g.alchemy.com/v2/{key}"),
            ("ankr", "https://rpc.ankr.com/robinhood_mainnet/{key}"),
        ],
        33139 => vec![
            ("alchemy", "https://apechain-mainnet.g.alchemy.com/v2/{key}"),
        ],
        56 => vec![
            ("alchemy", "https://bnb-mainnet.g.alchemy.com/v2/{key}"),
            ("ankr", "https://rpc.ankr.com/bsc/{key}"),
        ],
        11155111 => vec![
            ("alchemy", "https://eth-sepolia.g.alchemy.com/v2/{key}"),
            ("ankr", "https://rpc.ankr.com/eth_sepolia/{key}"),
            ("infura", "https://sepolia.infura.io/v3/{key}"),
        ],
        _ => Vec::new(),
    }
}

/// Enabled registry endpoints first (with `{key}` expanded), then any
/// configured RPC provider templates (`alchemy`, `ankr`, `infura`) that have
/// active keys in `provider_credentials`, then the chain row's comma-separated
/// fallback list. Duplicates are dropped so an endpoint configured in both
/// places is only tried once.
pub fn rpc_candidates(chain_id: i64, fallback: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Ok(rows) = list_rpc_endpoints(Some(chain_id)) {
        for row in rows.into_iter().filter(|r| r.enabled) {
            for expanded in expand_rpc_url(&row.url) {
                if !out.contains(&expanded) {
                    out.push(expanded);
                }
            }
        }
    }
    for (_provider, tmpl) in provider_rpc_templates(chain_id) {
        for expanded in expand_rpc_url(tmpl) {
            if !out.contains(&expanded) {
                out.push(expanded);
            }
        }
    }
    for url in endpoint_list(fallback) {
        for expanded in expand_rpc_url(&url) {
            if !expanded.is_empty() && !out.contains(&expanded) {
                out.push(expanded);
            }
        }
    }
    out
}

/// One shared client for every JSON-RPC call: a client per call meant a fresh
/// TCP+TLS handshake on each request, which is the dominant cost inside a
/// launch second. Keep-alive keeps the pool warm between the prep pass and the
/// fire path (OSNM-Z's `warm_submission_endpoint` relies on the same reuse).
static RPC_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

fn rpc_client() -> &'static reqwest::Client {
    RPC_CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            // Do not forward credentials or signed transaction bodies to a
            // different origin via an HTTP redirect.
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() < 5 && attempt.previous().first()
                    .is_some_and(|first| first.origin() == attempt.url().origin()) {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .user_agent(concat!("aegis/", env!("CARGO_PKG_VERSION")))
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_keepalive(Duration::from_secs(30))
            .build()
            .expect("rpc client")
    })
}

/// Execute a JSON-RPC call using the chain's resolved `rpc_candidates` list
/// (registry endpoints, expanded `{key}` templates, and chain fallback URLs),
/// failing over on transport/provider errors while returning deterministic
/// `eth_call` reverts immediately.
pub async fn rpc_call_chain(
    chain_id: i64,
    fallback: &str,
    method: &str,
    params: serde_json::Value,
) -> AppResult<serde_json::Value> {
    let candidates = rpc_candidates(chain_id, fallback);
    if candidates.is_empty() {
        return Err(AppError::Rpc(format!(
            "no RPC endpoint configured for chain {chain_id}"
        )));
    }
    let mut last_err: Option<AppError> = None;
    for url in &candidates {
        match rpc_call(url, method, params.clone()).await {
            Ok(v) => return Ok(v),
            Err(e) => {
                if method == "eth_call" {
                    let lower = e.to_string().to_ascii_lowercase();
                    if lower.contains("execution reverted")
                        || lower.contains("\"code\":3")
                        || lower.contains("\"code\": 3")
                    {
                        return Err(e);
                    }
                }
                last_err = Some(e);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| AppError::Rpc("all RPC endpoints failed".into())))
}

pub async fn rpc_call(rpc_url: &str, method: &str, params: serde_json::Value) -> AppResult<serde_json::Value> {
    let client = rpc_client();
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params,
    });

    let mut attempt = 0u32;
    loop {
        let mut retryable = false;
        let attempt_result: AppResult<serde_json::Value> = async {
            let resp = client
                .post(rpc_url)
                .json(&body)
                .send()
                .await
                .map_err(|e| {
                    retryable = e.is_timeout() || e.is_connect() || (e.is_request() && !e.is_builder());
                    AppError::Rpc(redact_urls_in(&e.to_string()))
                })?;
            let status = resp.status();
            if is_transient_status(status.as_u16()) {
                retryable = true;
                return Err(AppError::Rpc(format!("HTTP {status}")));
            }
            if !status.is_success() {
                // Keep the body: providers explain 4xx rejections there
                // ("block range greater than 1000 max", "limited to a 2,000
                // range") — without it every oversized getLogs reads as an
                // opaque "HTTP 400" and nothing can react to the cause.
                let body = resp.text().await.unwrap_or_default();
                let mut snippet: String = body
                    .chars()
                    .take(240)
                    .collect();
                snippet = snippet.replace(['\n', '\r', '\t'], " ").trim().to_string();
                let msg = if snippet.is_empty() {
                    format!("HTTP {status}")
                } else {
                    format!("HTTP {status} {snippet}")
                };
                return Err(AppError::Rpc(msg));
            }
            let v: serde_json::Value = resp
                .json()
                .await
                .map_err(|e| {
                    retryable = e.is_timeout() || e.is_body();
                    AppError::Rpc(redact_urls_in(&e.to_string()))
                })?;
            if let Some(err) = v.get("error") {
                retryable = transient_rpc_error(err);
                return Err(AppError::Rpc(err.to_string()));
            }
            Ok(v)
        }
        .await;

        match attempt_result {
            Ok(v) => return Ok(v),
            Err(e) => {
                // A second send could mask a lost acknowledgement with a
                // deterministic rejection. Let the broadcaster track every reply.
                if method == "eth_sendRawTransaction" || !retryable || attempt >= RPC_MAX_ATTEMPTS {
                    return Err(e);
                }
                tokio::time::sleep(Duration::from_millis(backoff_delay_ms(attempt))).await;
                attempt += 1;
            }
        }
    }
}

/// One endpoint's outcome as fed to [`evaluate_chain_probes`].
struct EndpointOutcome {
    /// `Err` = the `eth_chainId` call itself failed (transport/parse; message
    /// is display-ready). `Ok` = the id the node returned.
    chain_id: Result<i64, String>,
    block_number: Option<u64>,
    call_ok: bool,
    latency_ms: u64,
}

/// Fold per-endpoint probe results into the command verdict: the first
/// endpoint that both reports the configured chain id *and* passes the
/// eth_call capability probe wins; otherwise every failure is joined into one
/// error with URLs redacted. A dead provider in the list can no longer fail a
/// chain whose other endpoint is healthy.
fn evaluate_chain_probes(
    expected: i64,
    outcomes: &[(String, EndpointOutcome)],
) -> RpcTestResult {
    if let Some((_, pass)) = outcomes
        .iter()
        .find(|(_, o)| matches!(&o.chain_id, Ok(cid) if *cid == expected && o.call_ok))
    {
        return RpcTestResult {
            ok: true,
            chain_id_returned: pass.chain_id.as_ref().ok().copied(),
            block_number: pass.block_number,
            latency_ms: Some(pass.latency_ms),
            error: None,
            eth_call_ok: Some(true),
        };
    }
    let mut failures = Vec::new();
    let mut last_cid = None;
    let mut last_blk = None;
    for (url, o) in outcomes {
        if o.block_number.is_some() {
            last_blk = o.block_number;
        }
        let why = match &o.chain_id {
            Ok(cid) => {
                last_cid = Some(*cid);
                if *cid != expected {
                    format!("expected {expected}, got {cid}")
                } else {
                    "eth_call capability missing (this RPC may fail on mint tasks)".to_string()
                }
            }
            Err(e) => e.clone(),
        };
        failures.push(format!("{why} @ {url}"));
    }
    let any_call_ok = outcomes
        .iter()
        .any(|(_, o)| o.chain_id.is_ok() && o.call_ok);
    RpcTestResult {
        ok: false,
        chain_id_returned: last_cid,
        block_number: last_blk,
        latency_ms: Some(
            outcomes
                .iter()
                .map(|(_, o)| o.latency_ms)
                .max()
                .unwrap_or(0),
        ),
        error: Some(if failures.is_empty() {
            "no endpoint configured".to_string()
        } else {
            redact_urls_in(&failures.join(" | "))
        }),
        eth_call_ok: Some(any_call_ok),
    }
}

pub async fn test_chain(id: i64) -> AppResult<RpcTestResult> {
    let chain = list_chains()?
        .into_iter()
        .find(|c| c.id == id)
        .ok_or_else(|| AppError::NotFound(format!("chain {id}")))?;
    // Probe every listed endpoint in order and stop at the first that passes;
    // a single dead/misconfigured provider must not fail the whole chain.
    let mut outcomes: Vec<(String, EndpointOutcome)> = Vec::new();
    for url in rpc_candidates(chain.chain_id, &chain.rpc_url) {
        let (probe_cid, blk, call_ok, latency_ms, probe_err) = rpc_health_probe(&url).await;
        let chain_id = match probe_cid {
            Some(cid) => Ok(cid),
            None => Err(probe_err.unwrap_or_else(|| "chainId unreachable".to_string())),
        };
        outcomes.push((
            url,
            EndpointOutcome {
                chain_id,
                block_number: blk,
                call_ok,
                latency_ms,
            },
        ));
        let early = evaluate_chain_probes(chain.chain_id, &outcomes);
        if early.ok {
            wallet_store::log_activity(
                "rpc.test",
                &format!(
                    "{} RPC OK ({} ms, eth_call ok)",
                    chain.name,
                    early.latency_ms.unwrap_or(0)
                ),
                None,
                true,
            );
            return Ok(early);
        }
    }
    let result = evaluate_chain_probes(chain.chain_id, &outcomes);
    wallet_store::log_activity(
        "rpc.test",
        &format!(
            "{} RPC failed: {}",
            chain.name,
            result.error.as_deref().unwrap_or("unknown")
        ),
        None,
        false,
    );
    Ok(result)
}

pub async fn eth_chain_id(rpc_url: &str) -> AppResult<i64> {
    let target = expand_rpc_url(rpc_url)
        .into_iter()
        .next()
        .unwrap_or_else(|| rpc_url.to_string());
    let v = rpc_call(&target, "eth_chainId", serde_json::json!([])).await?;
    let hex_id = v
        .get("result")
        .and_then(|r| r.as_str())
        .ok_or_else(|| AppError::Rpc("missing result".into()))?;
    i64::from_str_radix(hex_id.trim_start_matches("0x"), 16)
        .map_err(|_| AppError::Rpc("bad chainId".into()))
}

/// Light capability probe: eth_chainId + eth_blockNumber + a trivial
/// eth_call (ERC20 totalSupply selector 0x18160ddd on the zero address) run
/// concurrently in a single round-trip.
/// Returns (chain_id, block_number, eth_call_ok, latency_ms, error_msg).
pub async fn rpc_health_probe(url: &str) -> (Option<i64>, Option<u64>, bool, u64, Option<String>) {
    if url.contains("{key}") {
        let expanded = expand_rpc_url(url);
        let Some(first) = expanded.first() else {
            return (
                None,
                None,
                false,
                0,
                Some("API key required for {key} template — add key in API Settings".into()),
            );
        };
        return Box::pin(rpc_health_probe(first)).await;
    }

    let start = std::time::Instant::now();

    let cid_fut = eth_chain_id(url);
    let blk_fut = rpc_call(url, "eth_blockNumber", serde_json::json!([]));
    let call_fut = rpc_call(
        url,
        "eth_call",
        serde_json::json!([{ "to": "0x0000000000000000000000000000000000000000", "data": "0x18160ddd" }, "latest"]),
    );

    let (cid_res, blk_res, call_res) = tokio::join!(cid_fut, blk_fut, call_fut);
    let latency_ms = start.elapsed().as_millis() as u64;

    let (chain_id, cid_err) = match cid_res {
        Ok(id) => (Some(id), None),
        Err(e) => (None, Some(redact_urls_in(&e.to_string()))),
    };

    let block_number = match blk_res {
        Ok(v) => v
            .get("result")
            .and_then(|r| r.as_str())
            .and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok()),
        Err(_) => None,
    };

    let call_ok = match call_res {
        Ok(_) => true,
        Err(AppError::Rpc(msg)) => {
            // A revert (code 3 / "execution reverted") means the node executed the call — that's OK.
            // -32603 / "Internal error" / HTTP errors / method not supported mean it failed.
            let lower = msg.to_lowercase();
            (lower.contains("revert")
                || lower.contains("\"code\":3")
                || lower.contains("\"code\": 3"))
                && !lower.contains("internal error")
                && !lower.contains("-32603")
        }
        Err(_) => false,
    };

    let err_msg = if chain_id.is_none() {
        Some(cid_err.unwrap_or_else(|| "chainId unreachable".into()))
    } else if !call_ok {
        Some("eth_call capability missing (this RPC may fail on mint tasks — add another endpoint as fallback)".into())
    } else {
        None
    };

    (chain_id, block_number, call_ok, latency_ms, err_msg)
}
pub async fn native_balance(rpc_url: &str, address: &str) -> AppResult<String> {
    let v = rpc_call(
        rpc_url,
        "eth_getBalance",
        serde_json::json!([address, "latest"]),
    )
    .await?;
    v.get("result")
        .and_then(|r| r.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| AppError::Rpc("missing balance".into()))
}

pub async fn block_number(rpc_url: &str) -> AppResult<u64> {
    let v = rpc_call(rpc_url, "eth_blockNumber", serde_json::json!([])).await?;
    let hex_id = v
        .get("result")
        .and_then(|r| r.as_str())
        .ok_or_else(|| AppError::Rpc("missing blockNumber".into()))?;
    u64::from_str_radix(hex_id.trim_start_matches("0x"), 16)
        .map_err(|_| AppError::Rpc("bad block".into()))
}

pub async fn block_number_chain(chain_id: i64, fallback: &str) -> AppResult<u64> {
    let v = rpc_call_chain(chain_id, fallback, "eth_blockNumber", serde_json::json!([])).await?;
    let hex_id = v
        .get("result")
        .and_then(|r| r.as_str())
        .ok_or_else(|| AppError::Rpc("missing blockNumber".into()))?;
    u64::from_str_radix(hex_id.trim_start_matches("0x"), 16)
        .map_err(|_| AppError::Rpc("bad block".into()))
}

pub async fn get_logs(
    rpc_url: &str,
    from_block: u64,
    to_block: u64,
    address: Option<&str>,
    topics: Vec<Option<String>>,
) -> AppResult<serde_json::Value> {
    let topics = topics
        .into_iter()
        .map(|t| match t {
            Some(s) => serde_json::json!(s),
            None => serde_json::Value::Null,
        })
        .collect();
    get_logs_value(rpc_url, from_block, to_block, address, topics).await
}

/// eth_getLogs with raw topic values (string | array | null) — supports
/// OR-lists (`[addrA, addrB]`) that Option<String> topics cannot express.
pub async fn get_logs_value(
    rpc_url: &str,
    from_block: u64,
    to_block: u64,
    address: Option<&str>,
    topics: Vec<serde_json::Value>,
) -> AppResult<serde_json::Value> {
    let mut filter = serde_json::json!({
        "fromBlock": format!("0x{:x}", from_block),
        "toBlock": format!("0x{:x}", to_block),
    });
    if let Some(a) = address {
        filter["address"] = serde_json::json!(a);
    }
    if !topics.is_empty() {
        filter["topics"] = serde_json::Value::Array(topics);
    }
    let v = rpc_call(rpc_url, "eth_getLogs", serde_json::json!([filter])).await?;
    Ok(v.get("result").cloned().unwrap_or(serde_json::Value::Null))
}

/// RPC rejected the block range (result/size limits) — the adaptive fetcher
/// should halve its span. Transient HTTP errors (429/5xx) are NOT matched so
/// they stay with rpc_call's retry/backoff. Providers also express range
/// limits as HTTP 400/413 with the explanation in the body ("block range
/// greater than 1000 max", "limited to a 2,000 range") — those are matched
/// too now that rpc_call keeps the body in the message.
pub fn is_range_error(e: &AppError) -> bool {
    let s = e.to_string().to_lowercase();
    [
        "range",
        "too large",
        "too many",
        "more than",
        "exceed",
        "max results",
        "query returned",
        "block span",
        "http 400",
        "http 413",
    ]
    .iter()
    .any(|k| s.contains(k))
}

/// eth_getLogs over [from..to] that tries the whole range in one request
/// (fast chains allow 70M+ blocks) and halves the span when the RPC enforces
/// range/result limits — including HTTP 400/413 rejections (Ink: max 1000
/// blocks, Base: max 2000). Halving goes below the old 2000 floor: some
/// providers only allow 1000, so the span can shrink as far as 1 block.
/// When the chain row lists multiple endpoints, requests rotate across them
/// to spread load. `on_tick(scanned_blocks, total_blocks)` fires after each
/// successful chunk.
pub async fn get_logs_adaptive_candidates(
    endpoints: &[String],
    from_block: u64,
    to_block: u64,
    address: Option<&str>,
    topics: Vec<serde_json::Value>,
    on_tick: Option<&(dyn Fn(u64, u64) + Sync)>,
) -> AppResult<Vec<serde_json::Value>> {
    let mut out: Vec<serde_json::Value> = Vec::new();
    if to_block < from_block {
        return Ok(out);
    }
    if endpoints.is_empty() {
        return Err(AppError::Rpc("no RPC endpoint configured for getLogs".into()));
    }
    let total = to_block - from_block + 1;
    let mut start = from_block;
    let mut span = total;
    let mut scanned = 0u64;
    let mut endpoint_i = 0usize;
    while start <= to_block {
        let end = (start + span - 1).min(to_block);
        let url = &endpoints[endpoint_i % endpoints.len()];
        endpoint_i += 1;
        match get_logs_value(url, start, end, address, topics.clone()).await {
            Ok(res) => {
                if let Some(arr) = res.as_array() {
                    out.extend(arr.iter().cloned());
                }
                scanned += end - start + 1;
                if let Some(t) = on_tick {
                    t(scanned, total);
                }
                start = end + 1;
            }
            Err(e) if is_range_error(&e) && end > start => {
                span = (end - start).div_ceil(2);
            }
            Err(e) if is_range_error(&e) => {
                // Rejected even at a 1-block span — not a range problem the
                // fetcher can walk around. Say so instead of a bare 400.
                return Err(AppError::Rpc(format!(
                    "getLogs rejected even at a 1-block span via {} — provider-side restriction: {e}",
                    redact_rpc(url)
                )));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// Split a chain row's `rpc_url` into individual endpoints (comma or
/// whitespace separated) and trim empties. Pollers rotate over the list so a
/// single dead provider cannot blind a receipt check.
pub fn endpoint_list(rpc_url: &str) -> Vec<String> {
    let out: Vec<String> = rpc_url
        .split([',', ' ', '\n', '\t'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    if out.is_empty() {
        vec![rpc_url.to_string()]
    } else {
        out
    }
}

pub async fn get_transaction_count(rpc_url: &str, address: &str) -> AppResult<u64> {
    let v = rpc_call(
        rpc_url,
        "eth_getTransactionCount",
        serde_json::json!([address, "pending"]),
    )
    .await?;
    let hex_id = v
        .get("result")
        .and_then(|r| r.as_str())
        .ok_or_else(|| AppError::Rpc("missing nonce".into()))?;
    u64::from_str_radix(hex_id.trim_start_matches("0x"), 16)
        .ok().filter(|n| i64::try_from(*n).is_ok())
        .ok_or_else(|| AppError::Rpc("bad nonce".into()))
}

pub async fn estimate_gas(rpc_url: &str, tx: serde_json::Value) -> AppResult<u64> {
    let v = rpc_call(rpc_url, "eth_estimateGas", serde_json::json!([tx])).await?;
    let hex_id = v
        .get("result")
        .and_then(|r| r.as_str())
        .ok_or_else(|| AppError::Rpc("missing gas".into()))?;
    u64::from_str_radix(hex_id.trim_start_matches("0x"), 16)
        .map_err(|_| AppError::Rpc("bad gas".into()))
}

pub async fn gas_price(rpc_url: &str) -> AppResult<u128> {
    let v = rpc_call(rpc_url, "eth_gasPrice", serde_json::json!([])).await?;
    let hex_id = v
        .get("result")
        .and_then(|r| r.as_str())
        .ok_or_else(|| AppError::Rpc("missing gasPrice".into()))?;
    u128::from_str_radix(hex_id.trim_start_matches("0x"), 16)
        .map_err(|_| AppError::Rpc("bad gasPrice".into()))
}

pub(crate) fn signed_tx_hash(raw: &str) -> AppResult<String> {
    let bytes = hex::decode(raw.trim_start_matches("0x"))
        .map_err(|_| AppError::Invalid("signed transaction is not hex".into()))?;
    Ok(format!("0x{}", hex::encode(alloy::primitives::keccak256(&bytes))))
}

fn validate_broadcast(v: &serde_json::Value, expected: String) -> AppResult<String> {
    if v.get("result").and_then(|r| r.as_str()).is_some_and(|h| h.eq_ignore_ascii_case(&expected)) {
        Ok(expected)
    } else {
        // The RPC may have accepted the bytes. Never track an unrelated hash.
        Err(AppError::Rpc("ambiguous broadcast: RPC transaction hash mismatch".into()))
    }
}

pub async fn send_raw_transaction(rpc_url: &str, raw: &str) -> AppResult<String> {
    let expected = signed_tx_hash(raw)?;
    let v = rpc_call(
        rpc_url,
        "eth_sendRawTransaction",
        serde_json::json!([raw]),
    )
    .await?;
    validate_broadcast(&v, expected)
}

pub async fn get_receipt(rpc_url: &str, tx_hash: &str) -> AppResult<Option<serde_json::Value>> {
    let v = rpc_call(rpc_url, "eth_getTransactionReceipt", serde_json::json!([tx_hash])).await?;
    parse_receipt(v, tx_hash)
}

fn parse_receipt(mut v: serde_json::Value, tx_hash: &str) -> AppResult<Option<serde_json::Value>> {
    let result = v.get_mut("result")
        .ok_or_else(|| AppError::Rpc("missing receipt result".into()))?;
    if result.is_null() {
        return Ok(None);
    }
    if !result.get("transactionHash").and_then(|v| v.as_str())
        .is_some_and(|h| h.eq_ignore_ascii_case(tx_hash))
        || !matches!(result.get("status").and_then(|v| v.as_str()), Some("0x0" | "0x1"))
    {
        return Err(AppError::Rpc("invalid receipt status or transaction hash".into()));
    }
    Ok(Some(result.take()))
}

const RPC_MAX_ATTEMPTS: u32 = 3;

/// Replace every http(s) URL in `msg` with `scheme://host/...`.
///
/// RPC endpoints routinely carry API keys in the path (Alchemy, Infura) and
/// reqwest's transport errors append the full URL to their Display output.
/// Anything logged or persisted must go through this first — the app's own
/// `api_keys` table encrypts keys at rest, so leaking one via a log row would
/// defeat that.
pub fn redact_urls_in(msg: &str) -> String {
    const MARKERS: [&str; 2] = ["https://", "http://"];
    const STOP: [char; 8] = [' ', ')', '\'', '"', ',', '\n', '\t', '`'];
    let mut out = String::with_capacity(msg.len());
    let lower = msg.to_ascii_lowercase();
    let mut search = lower.as_str();
    let mut rest = msg;
    loop {
        let mut best: Option<(usize, &'static str)> = None;
        for m in MARKERS {
            if let Some(i) = search.find(m) {
                if best.map(|(b, _)| i < b).unwrap_or(true) {
                    best = Some((i, m));
                }
            }
        }
        let Some((start, scheme)) = best else {
            out.push_str(rest);
            break;
        };
        let after = &rest[start + scheme.len()..];
        let end = after
            .find(|c: char| STOP.contains(&c))
            .unwrap_or(after.len());
        let url_end = start + scheme.len() + end;
        let body = &rest[start + scheme.len()..url_end];
        let host_end = body.find(['/', '?', '#']).unwrap_or(body.len());
        let authority = &body[..host_end];
        let host = authority
            .rsplit_once('@')
            .map(|(_, h)| h)
            .unwrap_or(authority);
        out.push_str(&rest[..start]);
        out.push_str(scheme);
        out.push_str(host);
        out.push_str("/...");
        rest = &rest[url_end..];
        search = &search[url_end..];
    }
    out
}

/// Single-URL form: `https://eth-mainnet.g.alchemy.com/v2/SECRET` →
/// `https://eth-mainnet.g.alchemy.com/...`
pub fn redact_rpc(url: &str) -> String {
    redact_urls_in(url)
}

fn transient_rpc_error(error: &serde_json::Value) -> bool {
    let code = error.get("code").and_then(|v| v.as_i64());
    let msg = error.get("message").and_then(|v| v.as_str()).unwrap_or_default().to_ascii_lowercase();
    if matches!(code, Some(3 | -32700 | -32600 | -32601 | -32602 | -32003))
        || ["revert", "invalid param", "nonce", "insufficient funds", "underpriced",
            "already known", "block range", "too many results"].iter().any(|s| msg.contains(*s))
    {
        return false;
    }
    code == Some(429)
        || ["rate limit", "too many requests", "timeout", "timed out", "server busy",
            "server is busy", "temporarily unavailable"].iter().any(|s| msg.contains(*s))
}

fn is_transient_status(status: u16) -> bool {
    status == 429 || (500..=599).contains(&status)
}

fn backoff_delay_ms(attempt: u32) -> u64 {
    1_000u64 << attempt.min(3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rpc_keys_use_the_parsed_host_and_never_a_url_substring() {
        for (provider, template) in provider_rpc_templates(1) {
            assert_eq!(rpc_key_provider(template).unwrap().0, provider);
        }
        for template in [
            "https://example.invalid/infura.io/{key}",
            "https://alchemy.com.example.invalid/{key}",
            "https://otherankr.com/?api={key}",
        ] {
            assert_eq!(rpc_key_provider(template).unwrap().0, "custom");
        }
        for template in [
            "https://{key}.alchemy.com/v2",
            "https://user@example.invalid/{key}",
            "http://rpc.ankr.com/eth/{key}",
        ] {
            assert!(rpc_key_provider(template).is_none());
        }
    }

    #[test]
    fn mismatched_rpc_hash_cannot_replace_the_local_hash() {
        let hash = signed_tx_hash("0x010203").unwrap();
        let good = serde_json::json!({"result": hash.to_uppercase()});
        assert_eq!(validate_broadcast(&good, hash.clone()).unwrap(), hash);
        for bad in [serde_json::json!({}), serde_json::json!({"result": "0xabc"})] {
            assert!(validate_broadcast(&bad, hash.clone()).is_err());
        }
    }

    #[test]
    fn receipt_requires_explicit_result_matching_hash_and_status() {
        use serde_json::json;
        assert!(parse_receipt(json!({"result": null}), "0xa").unwrap().is_none());
        assert!(parse_receipt(json!({}), "0xa").is_err());
        for invalid in [
            json!({}), json!({"transactionHash":"0xa"}), json!({"status":"0x1"}),
            json!({"transactionHash":"0xb","status":"0x1"}),
            json!({"transactionHash":"0xa","status":"0x2"}),
        ] {
            assert!(parse_receipt(json!({"result": invalid}), "0xa").is_err());
        }
        for status in ["0x0", "0x1"] {
            let v = json!({"result": {"transactionHash":"0xA","status":status}});
            assert_eq!(parse_receipt(v, "0xa").unwrap().unwrap()["status"], status);
        }
    }

    #[test]
    fn deterministic_rpc_errors_do_not_back_off() {
        for (code, message) in [(3, "timeout"), (-32602, "invalid params"), (-32000, "execution reverted: server busy"),
            (-32000, "nonce too low"), (-32000, "insufficient funds"), (-32005, "block range too large"), (-32603, "unknown")] {
            assert!(!transient_rpc_error(&serde_json::json!({ "code": code, "message": message })));
        }
        for (code, message) in [(429, "quota"), (-32005, "rate limit exceeded"), (-32603, "server busy"), (-32000, "timeout")] {
            assert!(transient_rpc_error(&serde_json::json!({ "code": code, "message": message })));
        }
    }

    #[test]
    fn transient_statuses_are_429_and_5xx() {
        assert!(is_transient_status(429));
        assert!(is_transient_status(500));
        assert!(is_transient_status(502));
        assert!(is_transient_status(503));
        assert!(!is_transient_status(400));
        assert!(!is_transient_status(401));
        assert!(!is_transient_status(404));
    }

    #[test]
    fn backoff_delays_grow_exponentially() {
        assert_eq!(backoff_delay_ms(0), 1_000);
        assert_eq!(backoff_delay_ms(1), 2_000);
        assert_eq!(backoff_delay_ms(2), 4_000);
        assert_eq!(backoff_delay_ms(3), 8_000);
    }

    #[test]
    fn endpoint_list_splits_and_trims() {
        assert_eq!(
            endpoint_list("https://a.example, https://b.example"),
            vec!["https://a.example".to_string(), "https://b.example".to_string()]
        );
        assert_eq!(endpoint_list(" https://c.example ,"), vec!["https://c.example".to_string()]);
        assert_eq!(endpoint_list("https://d.example"), vec!["https://d.example".to_string()]);
        // Empty input still yields something pollable instead of a panic.
        assert_eq!(endpoint_list(""), vec!["".to_string()]);
        assert_eq!(endpoint_list("  ,\n ").len(), 1); // degenerate input
    }

    /// Real provider rejections captured live: Ink returns HTTP 400 with
    /// "block range greater than 1000 max", Base returns HTTP 413 with
    /// "limited to a 2,000 range" — the adaptive fetcher must treat all of
    /// these as "halve the span", not a dead end.
    #[test]
    fn range_error_detection_covers_http_400_413_bodies() {
        assert!(is_range_error(&AppError::Rpc(
            "HTTP 400 {\"jsonrpc\":\"2.0\",\"error\":{\"code\":-32602,\"message\":\"block range greater than 1000 max\"}}".into()
        )));
        assert!(is_range_error(&AppError::Rpc(
            "HTTP 413 {\"jsonrpc\":\"2.0\",\"error\":{\"code\":-32614,\"message\":\"eth_getLogs is limited to a 2,000 range\"}}".into()
        )));
        // Body-less 400s (some gateways) still signal "shrink the range".
        assert!(is_range_error(&AppError::Rpc("HTTP 400 Bad Request".into())));
        assert!(!is_range_error(&AppError::Rpc("HTTP 502".into())));
        assert!(!is_range_error(&AppError::Rpc("HTTP 401 unauthorized".into())));
    }

    fn passing(url: &str, latency: u64) -> (String, EndpointOutcome) {
        (
            url.to_string(),
            EndpointOutcome {
                chain_id: Ok(8453),
                block_number: Some(123456),
                call_ok: true,
                latency_ms: latency,
            },
        )
    }

    /// The false-negative the audit flagged: endpoint #1 is down, #2 is fine —
    /// the chain must test OK with the healthy endpoint's latency.
    #[test]
    fn chain_test_survives_a_dead_first_endpoint() {
        let outcomes = vec![
            (
                "https://dead.example/v2/KEY".to_string(),
                EndpointOutcome {
                    chain_id: Err("HTTP 502".into()),
                    block_number: None,
                    call_ok: false,
                    latency_ms: 300,
                },
            ),
            passing("http://100.79.165.20:8549", 95),
        ];
        let r = evaluate_chain_probes(8453, &outcomes);
        assert!(r.ok);
        assert_eq!(r.chain_id_returned, Some(8453));
        assert_eq!(r.block_number, Some(123456));
        assert_eq!(r.latency_ms, Some(95));
        assert_eq!(r.error, None);
        assert_eq!(r.eth_call_ok, Some(true));
    }

    #[test]
    fn chain_test_reports_chain_id_mismatch_with_redacted_url() {
        let outcomes = vec![(
            "https://rpc.example.com/v2/SUPERSECRET".to_string(),
            EndpointOutcome {
                chain_id: Ok(1),
                block_number: Some(100),
                call_ok: true,
                latency_ms: 42,
            },
        )];
        let r = evaluate_chain_probes(8453, &outcomes);
        assert!(!r.ok);
        let e = r.error.expect("error message");
        assert!(e.contains("expected 8453, got 1"), "{e}");
        assert!(!e.contains("SUPERSECRET"), "key leaked: {e}");
        assert!(
            e.contains("https://rpc.example.com/..."),
            "url not redacted: {e}"
        );
        assert_eq!(r.chain_id_returned, Some(1));
        assert_eq!(r.eth_call_ok, Some(true)); // call works — chain is wrong
    }

    #[test]
    fn chain_test_all_unreachable_is_reported_with_transport_errors() {
        let outcomes = vec![(
            "http://100.79.165.20:8548".to_string(),
            EndpointOutcome {
                chain_id: Err("HTTP 429".into()),
                block_number: None,
                call_ok: false,
                latency_ms: 7,
            },
        )];
        let r = evaluate_chain_probes(1, &outcomes);
        assert!(!r.ok);
        assert_eq!(r.chain_id_returned, None);
        assert_eq!(r.eth_call_ok, Some(false));
        assert!(r.error.unwrap().contains("HTTP 429"));
    }

    #[test]
    fn chain_test_eth_call_gap_marks_the_chain_unfit() {
        let outcomes = vec![(
            "https://ok.example".to_string(),
            EndpointOutcome {
                chain_id: Ok(8453),
                block_number: Some(100),
                call_ok: false,
                latency_ms: 10,
            },
        )];
        let r = evaluate_chain_probes(8453, &outcomes);
        assert!(!r.ok);
        assert_eq!(r.eth_call_ok, Some(false));
        assert!(r.error.unwrap().contains("eth_call"));
    }

    #[test]
    fn redact_strips_api_keys_from_rpc_urls() {
        assert_eq!(
            redact_rpc("https://eth-mainnet.g.alchemy.com/v2/alch_SUPERSECRET"),
            "https://eth-mainnet.g.alchemy.com/..."
        );
        // Host (and port) survive; only the path is dropped.
        assert_eq!(redact_rpc("http://100.79.165.20:8547"), "http://100.79.165.20:8547/...");
    }

    #[test]
    fn redact_covers_urls_embedded_in_messages() {
        let msg = "error sending request for url (https://rpc.example.com/v2/KEY123): timed out";
        let out = redact_urls_in(msg);
        assert!(!out.contains("KEY123"), "key leaked: {out}");
        assert!(out.contains("https://rpc.example.com/..."), "lost url: {out}");
        assert!(out.contains("timed out"), "lost suffix: {out}");

        // Two URLs in one string, mixed with non-url text.
        let two = "failed over from https://a.io/v1/x to https://b.io/v2/y after 429";
        let out2 = redact_urls_in(two);
        assert!(!out2.contains("/v1/x") && !out2.contains("/v2/y"), "{out2}");
        assert!(out2.contains("https://a.io/...") && out2.contains("https://b.io/..."), "{out2}");
    }

    #[test]
    fn redact_is_a_noop_without_urls() {
        assert_eq!(redact_urls_in("tx 0xabc reverted"), "tx 0xabc reverted");
        assert_eq!(redact_urls_in(""), "");
    }

    #[test]
    fn redact_strips_query_params_and_userinfo_secrets() {
        let q = redact_rpc("https://rpc.example.com?apikey=SECRET_QUERY");
        assert!(!q.contains("SECRET_QUERY"), "query secret leaked: {q}");
        assert_eq!(q, "https://rpc.example.com/...");

        let auth = redact_rpc("https://user:PASS123@rpc.example.com:8545/v2/KEY");
        assert!(!auth.contains("PASS123") && !auth.contains("user") && !auth.contains("KEY"), "userinfo leaked: {auth}");
        assert_eq!(auth, "https://rpc.example.com:8545/...");

        let frag = redact_rpc("https://rpc.example.com#token=ABC");
        assert!(!frag.contains("ABC"), "fragment secret leaked: {frag}");
        assert_eq!(frag, "https://rpc.example.com/...");
    }
}
