use crate::credentials;
use crate::error::{AppError, AppResult};
use crate::vault;
use crate::wallet_store;
use serde::Serialize;
use zeroize::Zeroizing;

#[derive(Serialize)]
pub struct ApiKeyRow {
    pub id: i64,
    pub provider: String,
    pub masked: String,
    pub base_url: Option<String>,
}

#[derive(Serialize)]
pub struct CredentialRow {
    pub id: i64,
    pub provider: String,
    pub label: String,
    pub masked: String,
    pub base_url: Option<String>,
    pub enabled: bool,
    pub sort: i64,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub last_error: Option<String>,
}

#[derive(Serialize)]
pub struct CredentialProbeResult {
    pub id: i64,
    pub provider: String,
    pub ok: bool,
    pub latency_ms: u64,
    pub detail: Option<String>,
    pub warning: Option<String>,
    pub error: Option<String>,
}

fn mask_key(k: &str) -> String {
    let chars: Vec<char> = k.chars().collect();
    if chars.len() <= 8 {
        return "••••".into();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

fn validate_provider(provider: &str) -> AppResult<String> {
    let p = provider.trim().to_ascii_lowercase();
    if p.is_empty()
        || p.len() > 40
        || !p
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(AppError::Invalid(
            "provider must be 1-40 chars of [a-z0-9_-]".into(),
        ));
    }
    Ok(p)
}

fn clean_base_url(base_url: Option<String>) -> AppResult<Option<String>> {
    let Some(raw) = base_url else {
        return Ok(None);
    };
    let url = raw.trim().to_string();
    if url.is_empty() {
        return Ok(None);
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(AppError::Invalid("base URL must be http(s)".into()));
    }
    if url.len() > 2048 {
        return Err(AppError::Invalid("base URL too long".into()));
    }
    Ok(Some(url))
}

fn provider_base_url(provider: &str, raw: Option<String>) -> AppResult<Option<String>> {
    let base = clean_base_url(raw)?;
    if provider == "custom" {
        let url = base.as_deref().and_then(|s| reqwest::Url::parse(s).ok())
            .ok_or_else(|| AppError::Invalid("custom RPC requires a Base URL".into()))?;
        if !url.has_host() || url.host_str().is_some_and(|h| h.contains(['{', '}']))
            || !url.username().is_empty() || url.password().is_some() {
            return Err(AppError::Invalid("use a fixed RPC host without embedded credentials".into()));
        }
    }
    Ok(base)
}

fn clean_label(label: Option<String>) -> String {
    label
        .unwrap_or_default()
        .trim()
        .chars()
        .take(64)
        .collect()
}

fn credential_row(id: i64) -> AppResult<CredentialRow> {
    let row = crate::db::with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, provider, label, key_enc, nonce, base_url, enabled, sort, created_at,
                    last_used_at, last_error
             FROM provider_credentials WHERE id = ?1",
        )?;
        let mut rows = stmt.query([id])?;
        let Some(r) = rows.next()? else {
            return Err(AppError::NotFound(format!("credential {id}")));
        };
        let ct: Vec<u8> = r.get(3)?;
        let nonce: Vec<u8> = r.get(4)?;
        let masked = match vault::decrypt(&nonce, &ct) {
            Ok(bytes) => mask_key(&String::from_utf8_lossy(&bytes)),
            Err(_) => "<unreadable>".to_string(),
        };
        Ok(CredentialRow {
            id: r.get(0)?,
            provider: r.get(1)?,
            label: r.get(2)?,
            masked,
            base_url: r.get(5)?,
            enabled: r.get::<_, i64>(6)? != 0,
            sort: r.get(7)?,
            created_at: r.get(8)?,
            last_used_at: r.get(9)?,
            last_error: r.get(10)?,
        })
    })?;
    Ok(row)
}

#[tauri::command]
pub fn credential_list() -> AppResult<Vec<CredentialRow>> {
    if !vault::is_unlocked()? {
        return Ok(vec![]);
    }
    let (rows, corrupt) = crate::db::with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, provider, label, key_enc, nonce, base_url, enabled, sort, created_at,
                    last_used_at, last_error
             FROM provider_credentials ORDER BY provider, sort, id",
        )?;
        let mut out = Vec::new();
        let mut corrupt: Vec<i64> = Vec::new();
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let ct: Vec<u8> = r.get(3)?;
            let nonce: Vec<u8> = r.get(4)?;
            let masked = match vault::decrypt(&nonce, &ct) {
                Ok(bytes) => mask_key(&String::from_utf8_lossy(&bytes)),
                Err(_) => {
                    corrupt.push(id);
                    "<unreadable>".to_string()
                }
            };
            out.push(CredentialRow {
                id,
                provider: r.get(1)?,
                label: r.get(2)?,
                masked,
                base_url: r.get(5)?,
                enabled: r.get::<_, i64>(6)? != 0,
                sort: r.get(7)?,
                created_at: r.get(8)?,
                last_used_at: r.get(9)?,
                last_error: r.get(10)?,
            });
        }
        Ok((out, corrupt))
    })?;
    for id in corrupt {
        wallet_store::log_activity(
            "api_key.error",
            &format!("Failed to decrypt credential #{id} (corrupt row or wrong vault session)"),
            None,
            false,
        );
    }
    Ok(rows)
}

#[tauri::command]
pub fn credential_add(
    provider: String,
    key: String,
    label: Option<String>,
    base_url: Option<String>,
) -> AppResult<CredentialRow> {
    let provider = validate_provider(&provider)?;
    let key = key.trim();
    if key.is_empty() {
        return Err(AppError::Invalid("key required".into()));
    }
    if !vault::is_unlocked()? {
        return Err(AppError::VaultLocked);
    }
    let base_url = provider_base_url(&provider, base_url)?;
    let label = clean_label(label);
    let (nonce, ct) = vault::encrypt(key.as_bytes())?;
    let id = crate::db::with_conn(|conn| {
        let sort: i64 = conn.query_row(
            "SELECT COALESCE(MAX(sort), -1) + 1 FROM provider_credentials WHERE provider = ?1",
            [&provider],
            |r| r.get(0),
        )?;
        conn.execute(
            "INSERT INTO provider_credentials(provider, label, key_enc, nonce, base_url, sort, enabled, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,1,?7)",
            rusqlite::params![provider, label, ct, nonce, base_url, sort, crate::db::now_ms()],
        )?;
        Ok(conn.last_insert_rowid())
    })?;
    wallet_store::log_activity(
        "api_key.add",
        &format!("Added credential for provider `{provider}`"),
        None,
        true,
    );
    credential_row(id)
}

#[tauri::command]
pub fn credential_set_enabled(id: i64, enabled: bool) -> AppResult<()> {
    if !vault::is_unlocked()? {
        return Err(AppError::VaultLocked);
    }
    let n = crate::db::with_conn(|conn| {
        Ok(conn.execute(
            "UPDATE provider_credentials SET enabled = ?1 WHERE id = ?2",
            rusqlite::params![enabled as i64, id],
        )?)
    })?;
    if n == 0 {
        return Err(AppError::NotFound(format!("credential {id}")));
    }
    wallet_store::log_activity(
        "api_key.enabled",
        &format!("Credential #{id} {}", if enabled { "enabled" } else { "disabled" }),
        None,
        true,
    );
    Ok(())
}

#[tauri::command]
pub fn credential_delete(id: i64) -> AppResult<()> {
    if !vault::is_unlocked()? {
        return Err(AppError::VaultLocked);
    }
    let n = crate::db::with_conn(|conn| {
        Ok(conn.execute("DELETE FROM provider_credentials WHERE id = ?1", [id])?)
    })?;
    if n == 0 {
        return Err(AppError::NotFound(format!("credential {id}")));
    }
    wallet_store::log_activity(
        "api_key.delete",
        &format!("Deleted credential #{id}"),
        None,
        true,
    );
    Ok(())
}

#[tauri::command]
pub fn credential_reorder(id: i64, direction: String) -> AppResult<()> {
    if !vault::is_unlocked()? {
        return Err(AppError::VaultLocked);
    }
    let dir = direction.trim().to_ascii_lowercase();
    if dir != "up" && dir != "down" {
        return Err(AppError::Invalid("direction must be 'up' or 'down'".into()));
    }
    crate::db::with_conn(|conn| {
        let provider: String = conn
            .query_row(
                "SELECT provider FROM provider_credentials WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .map_err(|_| AppError::NotFound(format!("credential {id}")))?;
        let mut stmt = conn.prepare(
            "SELECT id FROM provider_credentials WHERE provider = ?1 ORDER BY sort, id",
        )?;
        let mut ids: Vec<i64> = Vec::new();
        let mut rows = stmt.query([&provider])?;
        while let Some(r) = rows.next()? {
            ids.push(r.get(0)?);
        }
        let Some(pos) = ids.iter().position(|&x| x == id) else {
            return Ok(());
        };
        let target = if dir == "up" {
            if pos == 0 {
                return Ok(());
            }
            pos - 1
        } else {
            if pos + 1 >= ids.len() {
                return Ok(());
            }
            pos + 1
        };
        ids.swap(pos, target);
        for (idx, cid) in ids.iter().enumerate() {
            conn.execute(
                "UPDATE provider_credentials SET sort = ?1 WHERE id = ?2",
                rusqlite::params![idx as i64, cid],
            )?;
        }
        Ok(())
    })
}

fn same_origin(first: &reqwest::Url, next: &reqwest::Url) -> bool {
    first.origin() == next.origin() && next.username().is_empty() && next.password().is_none()
}

pub(crate) fn credential_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() < 5 && attempt.previous().first()
            .is_some_and(|first| same_origin(first, attempt.url())) {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

pub(crate) fn safe_provider_error(message: &str, key: &str) -> String {
    let msg = crate::chain::redact_urls_in(message);
    if key.is_empty() { msg } else { msg.replace(key, "[redacted]") }
}

#[tauri::command]
pub async fn credential_probe(id: i64) -> AppResult<CredentialProbeResult> {
    if !vault::is_unlocked()? {
        return Err(AppError::VaultLocked);
    }
    let (provider, ct, nonce, base_url): (String, Vec<u8>, Vec<u8>, Option<String>) =
        crate::db::with_conn(|conn| {
            conn.query_row(
                "SELECT provider, key_enc, nonce, base_url FROM provider_credentials WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map_err(|_| AppError::NotFound(format!("credential {id}")))
        })?;
    let bytes = vault::decrypt(&nonce, &ct).map_err(|_| AppError::Other("decrypt failed".into()))?;
    let key = Zeroizing::new(String::from_utf8_lossy(&bytes).trim().to_string());

    let client = reqwest::Client::builder()
        .redirect(credential_redirects())
        .timeout(std::time::Duration::from_secs(8))
        .user_agent(concat!("aegis/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| AppError::Other(e.to_string()))?;

    let start = std::time::Instant::now();
    let (ok, detail, warning, error) = match provider.as_str() {
        "opensea" => {
            let base = base_url
                .as_deref()
                .unwrap_or("https://api.opensea.io")
                .trim_end_matches('/');
            let url = format!("{base}/api/v2/collections?limit=1");
            match client
                .get(&url)
                .header("accept", "application/json")
                .header("x-api-key", key.as_str())
                .send()
                .await
            {
                Ok(resp) => {
                    let code = resp.status().as_u16();
                    if resp.status().is_success() {
                        (true, Some("Key accepted".into()), None, None)
                    } else if code == 429 {
                        (
                            true,
                            Some("Key accepted (rate limited)".into()),
                            Some("rate limited".into()),
                            None,
                        )
                    } else if code == 401 || code == 403 {
                        (false, None, None, Some(format!("Key rejected (HTTP {code})")))
                    } else {
                        (false, None, None, Some(format!("OpenSea HTTP {code}")))
                    }
                }
                Err(e) => (
                    false,
                    None,
                    None,
                    Some(crate::chain::redact_urls_in(&e.to_string())),
                ),
            }
        }
        "coinmarketcap" => {
            let url = "https://pro-api.coinmarketcap.com/v1/cryptocurrency/quotes/latest?symbol=ETH&convert=USDT";
            match client
                .get(url)
                .header("accept", "application/json")
                .header("X-CMC_PRO_API_KEY", key.as_str())
                .send()
                .await
            {
                Ok(resp) => {
                    let code = resp.status().as_u16();
                    if resp.status().is_success() {
                        let json: serde_json::Value = resp.json().await.unwrap_or_default();
                        let price = json
                            .pointer("/data/ETH/quote/USDT/price")
                            .and_then(|v| v.as_f64());
                        let msg = match price {
                            Some(p) => format!("ETH ${p:.2}"),
                            None => "Key accepted".into(),
                        };
                        (true, Some(msg), None, None)
                    } else if code == 429 {
                        (
                            true,
                            Some("Key accepted (rate limited)".into()),
                            Some("rate limited".into()),
                            None,
                        )
                    } else if code == 401 || code == 403 {
                        (false, None, None, Some(format!("Key rejected (HTTP {code})")))
                    } else {
                        (false, None, None, Some(format!("CMC HTTP {code}")))
                    }
                }
                Err(e) => (
                    false,
                    None,
                    None,
                    Some(crate::chain::redact_urls_in(&e.to_string())),
                ),
            }
        }
        "alchemy" | "ankr" | "infura" => {
            let rpc_url = if let Some(b) = base_url.as_deref().filter(|s| !s.is_empty()) {
                if b.contains("{key}") {
                    b.replace("{key}", key.as_str())
                } else {
                    format!("{}/{}", b.trim_end_matches('/'), key.as_str())
                }
            } else if provider == "alchemy" {
                format!("https://eth-mainnet.g.alchemy.com/v2/{}", key.as_str())
            } else if provider == "ankr" {
                format!("https://rpc.ankr.com/eth/{}", key.as_str())
            } else {
                format!("https://mainnet.infura.io/v3/{}", key.as_str())
            };
            let (_cid, blk, call_ok, _lat, err) = crate::chain::rpc_health_probe(&rpc_url).await;
            if let Some(b) = blk {
                if call_ok {
                    (true, Some(format!("Block #{b}")), None, None)
                } else {
                    (
                        true,
                        Some(format!("Block #{b}")),
                        Some("no eth_call".into()),
                        None,
                    )
                }
            } else {
                (
                    false,
                    None,
                    None,
                    Some(err.unwrap_or_else(|| "Key rejected or endpoint unreachable".into())),
                )
            }
        }
        "etherscan" => {
            let url = format!(
                "https://api.etherscan.io/v2/api?chainid=1&module=stats&action=ethprice&apikey={}",
                key.as_str()
            );
            match client.get(&url).send().await {
                Ok(resp) => {
                    let json: serde_json::Value = resp.json().await.unwrap_or_default();
                    let status = json.get("status").and_then(|v| v.as_str()).unwrap_or("0");
                    if status == "1" {
                        let usd = json
                            .pointer("/result/ethusd")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let msg = if usd.is_empty() {
                            "Key accepted".into()
                        } else {
                            format!("ETH ${usd}")
                        };
                        (true, Some(msg), None, None)
                    } else {
                        let result_msg = json
                            .get("result")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Key rejected");
                        (false, None, None, Some(result_msg.to_string()))
                    }
                }
                Err(e) => (
                    false,
                    None,
                    None,
                    Some(crate::chain::redact_urls_in(&e.to_string())),
                ),
            }
        }
        _ => {
            if let Some(b) = base_url.as_deref().filter(|s| !s.is_empty()) {
                let target = b.replace("{key}", key.as_str());
                let (_cid, blk, _call_ok, _lat, err) =
                    crate::chain::rpc_health_probe(&target).await;
                if let Some(b_num) = blk {
                    (true, Some(format!("Block #{b_num}")), None, None)
                } else {
                    (
                        false,
                        None,
                        None,
                        Some(err.unwrap_or_else(|| "Custom endpoint unreachable".into())),
                    )
                }
            } else {
                (
                    true,
                    Some("Stored in vault (set Base URL to probe)".into()),
                    None,
                    None,
                )
            }
        }
    };

    let error = error.map(|msg| safe_provider_error(&msg, &key));
    let latency_ms = start.elapsed().as_millis() as u64;
    let now = crate::db::now_ms();
    let _ = crate::db::with_conn(|conn| {
        if ok {
            conn.execute(
                "UPDATE provider_credentials SET last_used_at = ?1, last_error = NULL WHERE id = ?2",
                rusqlite::params![now, id],
            )?;
        } else if let Some(ref e) = error {
            conn.execute(
                "UPDATE provider_credentials SET last_error = ?1 WHERE id = ?2",
                rusqlite::params![e, id],
            )?;
        }
        Ok(())
    });

    Ok(CredentialProbeResult {
        id,
        provider,
        ok,
        latency_ms,
        detail,
        warning,
        error,
    })
}

/// Backend-internal: decrypt the first enabled credential for a provider.
/// Never exposed via IPC — the frontend only sees masked rows.
pub fn lookup(provider: &str) -> Option<String> {
    credentials::first_key(provider)
}

// ── Legacy single-key commands ──────────────────────────────────────
// Kept for old frontend builds and external scripts. They now operate on the
// first credential row for the provider, so there is one source of truth.

#[tauri::command]
pub fn api_key_set(provider: String, key: String, base_url: Option<String>) -> AppResult<()> {
    let provider = validate_provider(&provider)?;
    let key = key.trim();
    if key.is_empty() {
        return Err(AppError::Invalid("key required".into()));
    }
    if !vault::is_unlocked()? {
        return Err(AppError::VaultLocked);
    }
    let base_url = provider_base_url(&provider, base_url)?;
    let (nonce, ct) = vault::encrypt(key.as_bytes())?;
    crate::db::with_conn(|conn| {
        let n = conn.execute(
            "UPDATE provider_credentials SET key_enc = ?1, nonce = ?2, base_url = ?3
             WHERE id = (
               SELECT id FROM provider_credentials
               WHERE provider = ?4 ORDER BY sort, id LIMIT 1
             )",
            rusqlite::params![ct, nonce, base_url, provider],
        )?;
        if n == 0 {
            conn.execute(
                "INSERT INTO provider_credentials(provider, label, key_enc, nonce, base_url, sort, enabled, created_at)
                 VALUES (?1, 'default', ?2, ?3, ?4, 0, 1, ?5)",
                rusqlite::params![provider, ct, nonce, base_url, crate::db::now_ms()],
            )?;
        }
        Ok(())
    })?;
    wallet_store::log_activity(
        "api_key.set",
        &format!("Saved API key for provider `{provider}`"),
        None,
        true,
    );
    Ok(())
}

#[tauri::command]
pub fn api_key_list() -> AppResult<Vec<ApiKeyRow>> {
    let all = credential_list()?;
    let mut seen = std::collections::HashSet::new();
    Ok(all
        .into_iter()
        .filter(|row| seen.insert(row.provider.clone()))
        .map(|row| ApiKeyRow {
            id: row.id,
            provider: row.provider,
            masked: row.masked,
            base_url: row.base_url,
        })
        .collect())
}

#[tauri::command]
pub fn api_key_delete(id: i64) -> AppResult<()> {
    credential_delete(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_redirects_restrict_scheme_host_and_port() {
        let origin = reqwest::Url::parse("https://example.org/a").unwrap();
        assert!(same_origin(&origin, &origin.join("/b").unwrap()));
        for target in ["http://example.org", "https://example.org:8443", "https://example.org.invalid"] {
            assert!(!same_origin(&origin, &reqwest::Url::parse(target).unwrap()));
        }
        let msg = safe_provider_error("bad abc123 https://rpc.invalid/secret", "abc123");
        assert!(!msg.contains("abc123") && !msg.contains("secret"));
    }

    #[test]
    fn provider_is_normalized_and_validated() {
        assert_eq!(validate_provider(" OpenSea ").unwrap(), "opensea");
        assert!(validate_provider("").is_err());
        assert!(validate_provider("bad provider").is_err());
        assert!(validate_provider("a/b").is_err());
    }

    #[test]
    fn custom_provider_requires_a_fixed_origin() {
        assert!(provider_base_url("custom", None).is_err());
        assert!(provider_base_url("custom", Some("  ".into())).is_err());
        assert!(provider_base_url("custom", Some("https://{key}.test".into())).is_err());
        assert!(provider_base_url("custom", Some("https://example.test/rpc/{key}".into())).is_ok());
        assert!(provider_base_url("infura", None).unwrap().is_none());
    }

    #[test]
    fn base_url_requires_http_and_trims_empty() {
        assert_eq!(clean_base_url(None).unwrap(), None);
        assert_eq!(clean_base_url(Some("  ".into())).unwrap(), None);
        assert_eq!(
            clean_base_url(Some(" https://api.example.com ".into())).unwrap(),
            Some("https://api.example.com".into())
        );
        assert!(clean_base_url(Some("ftp://example.com".into())).is_err());
    }

    #[test]
    fn mask_keeps_only_edges() {
        assert_eq!(mask_key("short"), "••••");
        assert_eq!(mask_key("abcdefghijkl"), "abcd…ijkl");
    }
}
