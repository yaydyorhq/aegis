use crate::vault;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use zeroize::Zeroizing;

pub struct KeyEntry {
    pub id: i64,
    pub key: Zeroizing<String>,
}

/// Decrypted, enabled credentials for one provider. `current` is the key the
/// next request should use; `rotate` advances the cursor after a success or a
/// key-level failure. Loading is per client creation (cheap: clients are now
/// cached per wallet session), so a credential edit is visible immediately.
pub struct KeyPool {
    entries: Vec<KeyEntry>,
    idx: AtomicUsize,
}

static LAST_USED_WRITE_MS: OnceLock<Mutex<HashMap<i64, i64>>> = OnceLock::new();

impl KeyPool {
    pub fn load(provider: &str) -> Arc<Self> {
        let mut entries = Vec::new();
        if vault::is_unlocked().unwrap_or(false) {
            let rows = crate::db::with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT id, key_enc, nonce FROM provider_credentials
                     WHERE provider = ?1 AND enabled = 1
                     ORDER BY sort, id",
                )?;
                let mut rows = stmt.query([provider])?;
                let mut out = Vec::new();
                while let Some(row) = rows.next()? {
                    out.push((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                    ));
                }
                Ok(out)
            })
            .unwrap_or_default();
            for (id, ct, nonce) in rows {
                let Ok(bytes) = vault::decrypt(&nonce, &ct) else {
                    continue;
                };
                let Ok(text) = std::str::from_utf8(&bytes) else {
                    continue;
                };
                let key = Zeroizing::new(text.trim().to_string());
                if !key.is_empty() {
                    entries.push(KeyEntry { id, key });
                }
            }
        }
        Arc::new(Self {
            entries,
            idx: AtomicUsize::new(0),
        })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn current(&self) -> Option<&KeyEntry> {
        if self.entries.is_empty() {
            return None;
        }
        Some(&self.entries[self.idx.load(Ordering::Relaxed) % self.entries.len()])
    }

    pub fn rotate(&self) -> Option<&KeyEntry> {
        if self.entries.is_empty() {
            return None;
        }
        self.idx.fetch_add(1, Ordering::Relaxed);
        self.current()
    }

    pub fn mark_used(&self, id: i64) {
        // Hot path: one DB write per request would contend with the mint
        // scheduler's 60ms tick. Throttle per credential ID (once every 30s)
        // so rotating keys don't starve each other's timestamp/error clearing.
        let now = crate::db::now_ms();
        let map = LAST_USED_WRITE_MS.get_or_init(|| Mutex::new(HashMap::new()));
        {
            let mut guard = match map.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            if let Some(&previous) = guard.get(&id) {
                if now.saturating_sub(previous) < 30_000 {
                    return;
                }
            }
            guard.insert(id, now);
        }
        let _ = crate::db::with_conn(|conn| {
            conn.execute(
                "UPDATE provider_credentials SET last_used_at = ?1, last_error = NULL WHERE id = ?2",
                rusqlite::params![now, id],
            )?;
            Ok(())
        });
    }

    pub fn mark_error(&self, id: i64, msg: &str) {
        let msg = crate::chain::redact_urls_in(msg);
        let msg: String = msg.chars().take(240).collect();
        let _ = crate::db::with_conn(|conn| {
            conn.execute(
                "UPDATE provider_credentials SET last_error = ?1 WHERE id = ?2",
                rusqlite::params![msg, id],
            )?;
            Ok(())
        });
    }
}

/// First enabled credential for callers that only need one key (Etherscan,
/// CoinMarketCap). Rotation is handled by [`KeyPool`] on the OpenSea path.
pub fn first_key(provider: &str) -> Option<String> {
    all_keys(provider).into_iter().next()
}

/// All enabled credentials for `provider` in priority (`sort, id`) order.
pub fn all_keys(provider: &str) -> Vec<String> {
    matching_keys(provider, None)
}

fn same_origin(base: Option<&str>, target: &reqwest::Url) -> bool {
    base.and_then(|s| reqwest::Url::parse(s).ok())
        .is_some_and(|url| url.origin() == target.origin())
}

pub(crate) fn matching_keys(provider: &str, origin: Option<&reqwest::Url>) -> Vec<String> {
    if !vault::is_unlocked().unwrap_or(false) {
        return Vec::new();
    }
    let rows: Vec<(Vec<u8>, Vec<u8>)> = crate::db::with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT key_enc, nonce, base_url FROM provider_credentials
             WHERE provider = ?1 AND enabled = 1
             ORDER BY sort, id",
        )?;
        let mut rows = stmt.query([provider])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            if let Some(target) = origin {
                let base: Option<String> = r.get(2)?;
                if !same_origin(base.as_deref(), target) {
                    continue;
                }
            }
            out.push((r.get(0)?, r.get(1)?));
        }
        Ok(out)
    })
    .unwrap_or_default();

    let mut out = Vec::new();
    for (ct, nonce) in rows {
        if let Ok(plain) = vault::decrypt(&nonce, &ct) {
            if let Ok(text) = std::str::from_utf8(&plain) {
                let trimmed = text.trim().to_string();
                if !trimmed.is_empty() {
                    out.push(trimmed);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_rpc_credentials_are_bound_to_the_configured_origin() {
        let url = reqwest::Url::parse("https://node.example/api/{key}").unwrap();
        assert!(same_origin(Some("https://node.example:443/rpc"), &url));
        assert!(!same_origin(None, &url));
        assert!(!same_origin(Some("http://node.example"), &url));
        assert!(!same_origin(Some("https://node.example:8443"), &url));
        assert!(!same_origin(Some("https://other.example"), &url));
    }
}
