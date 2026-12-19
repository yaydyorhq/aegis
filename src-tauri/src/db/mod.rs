pub mod schema;

use crate::error::{AppError, AppResult};
use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static DB: OnceLock<Mutex<Connection>> = OnceLock::new();

pub fn init(db_path: &PathBuf) -> AppResult<()> {
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let conn = Connection::open(db_path)?;
    // Another process touching the file (backup tool, DB viewer, second app
    // instance) must wait its turn instead of failing with SQLITE_BUSY —
    // which would surface as "database is locked" exactly at mint fire time.
    conn.pragma_update(None, "busy_timeout", 5000)?;
    conn.execute_batch(schema::SCHEMA)?;
    migrate(&conn)?;
    seed_chains(&conn)?;
    let _ = DB.set(Mutex::new(conn));
    Ok(())
}

/// Lightweight migrations for existing installs (no migration framework).
/// Must run AFTER SCHEMA batch (tables exist) but the group index is created
/// only here — putting it in SCHEMA would crash old DBs where `group_id`
/// does not exist yet when CREATE INDEX runs.
fn migrate(conn: &Connection) -> AppResult<()> {
    // wallets.group_id — added for wallet groups feature
    ensure_column(
        conn,
        "wallets",
        "group_id",
        "INTEGER REFERENCES wallet_groups(id) ON DELETE SET NULL",
    )?;
    // Safe for both fresh + upgraded DBs (column is guaranteed present now)
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_wallets_group ON wallets(group_id)",
        [],
    )?;

    // mint_tasks — Create Task advanced fields
    ensure_column(conn, "mint_tasks", "function_name", "TEXT")?;
    ensure_column(conn, "mint_tasks", "is_hex", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "mint_tasks", "parameters", "TEXT")?;
    ensure_column(conn, "mint_tasks", "rpc_endpoints", "TEXT")?;
    ensure_column(conn, "mint_tasks", "flashbots", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "mint_tasks", "gas_limit", "TEXT")?;
    ensure_column(conn, "mint_tasks", "max_fee_gwei", "TEXT")?;
    ensure_column(conn, "mint_tasks", "priority_fee_gwei", "TEXT")?;
    ensure_column(conn, "mint_tasks", "nonce_override", "TEXT")?;
    ensure_column(conn, "mint_tasks", "scheduled_at", "INTEGER")?;
    ensure_column(conn, "mint_tasks", "delay_ms", "INTEGER NOT NULL DEFAULT 0")?;
    ensure_column(conn, "mint_tasks", "mode", "TEXT NOT NULL DEFAULT 'execute'")?;
    ensure_column(conn, "nft_cache", "opensea_url", "TEXT")?;
    ensure_column(
        conn,
        "nft_cache",
        "standard",
        "TEXT NOT NULL DEFAULT 'erc721'",
    )?;
    ensure_column(
        conn,
        "nft_cache",
        "quantity",
        "INTEGER NOT NULL DEFAULT 1",
    )?;
    ensure_column(conn, "nft_cache", "rarity_rank", "INTEGER")?;
    ensure_column(conn, "nft_cache", "rarity_max", "INTEGER")?;
    ensure_column(conn, "nft_cache", "collection_slug", "TEXT")?;
    ensure_column(
        conn,
        "mint_tasks",
        "poll_attempts",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        conn,
        "mint_tasks",
        "auto_retries",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    // Fire-time OpenSea mint data: JSON {collection, token_id} — the task
    // resolves SIWE + stage + MintAction when it fires instead of at enqueue.
    ensure_column(conn, "mint_tasks", "opensea_ref", "TEXT")?;
    // Fee-bump trail: when a stuck tx is re-signed with a higher fee the old
    // hash moves here, and the receipt poll checks both (either may mine).
    ensure_column(conn, "mint_tasks", "prev_tx_hash", "TEXT")?;
    ensure_column(
        conn,
        "mint_tasks",
        "bump_count",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    // Nonce handed out by the shared allocator for this attempt — lets every
    // terminal path give it back so the next task does not sign a gap nonce.
    ensure_column(conn, "mint_tasks", "tx_nonce", "INTEGER")?;
    // War window deadline (unix ms): a scheduled execute task whose tx reverts
    // on-chain before the drop opens (SeaDrop NotActive) is re-armed instead of
    // failed until this moment. NULL = legacy one-shot behavior.
    ensure_column(conn, "mint_tasks", "retry_until", "INTEGER")?;
    ensure_column(conn, "mint_tasks", "war_rearms", "INTEGER NOT NULL DEFAULT 0")?;
    // Task family: "mint" (default), "transfer", or "approval". The same durable
    // scheduler, nonce allocator and receipt poller drive all three; the column
    // keeps the Minting, Transfer and Bulk Sell pages from listing each other's work.
    ensure_column(
        conn,
        "mint_tasks",
        "kind",
        "TEXT NOT NULL DEFAULT 'mint'",
    )?;
    // Fund receipt polling: attempts accumulate across runner re-entries so a
    // dropped tx cannot keep a job's queue alive forever.
    ensure_column(
        conn,
        "fund_txs",
        "poll_attempts",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    // Nonce handed out by the shared allocator for this attempt — lets the
    // fund receipt poll hand it back when the tx proves to be a phantom
    // (stamped pre-broadcast, never accepted by any node).
    ensure_column(conn, "fund_txs", "tx_nonce", "INTEGER")?;
    migrate_api_keys(conn)?;
    Ok(())
}

/// One-time copy of the legacy single-key-per-provider rows into the
/// multi-credential table. The old table is left untouched so a downgrade can
/// still read it; nothing writes to it after this migration.
fn migrate_api_keys(conn: &Connection) -> AppResult<()> {
    const KEY: &str = "credentials.migrated_api_keys";
    let done: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [KEY], |r| r.get(0))
        .ok();
    if done.is_some() {
        return Ok(());
    }
    let now = now_ms();
    conn.execute(
        "INSERT INTO provider_credentials(provider, label, key_enc, nonce, base_url, sort, enabled, created_at)
         SELECT provider, '', key_enc, nonce, base_url, 0, 1, ?1 FROM api_keys
         WHERE NOT EXISTS (
           SELECT 1 FROM provider_credentials pc WHERE pc.provider = api_keys.provider
         )",
        [now],
    )?;
    conn.execute(
        "INSERT INTO meta(key, value) VALUES (?1, '1')
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [KEY],
    )?;
    Ok(())
}

/// SQLite identifiers (table/column) interpolated into raw SQL.
/// Only `[A-Za-z0-9_]` up to 64 chars — a future caller can never smuggle
/// user input into `PRAGMA table_info()` / `ALTER TABLE` via these params.
fn valid_ident(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Column declarations come from hardcoded callers, but still guard them:
/// no `;`, `--`, backticks or double quotes (comments / statement stacking).
fn valid_decl(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 160
        && s.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, ' ' | '_' | ',' | '(' | ')' | '\'' | '.')
        })
        && !s.contains("--")
        && !s.contains(';')
}

fn ensure_column(conn: &Connection, table: &str, name: &str, decl: &str) -> AppResult<()> {
    if !valid_ident(table) || !valid_ident(name) {
        return Err(AppError::Other(format!(
            "unsafe SQL identifier: {table}.{name}"
        )));
    }
    if !valid_decl(decl) {
        return Err(AppError::Other(format!(
            "unsafe column declaration for {name}"
        )));
    }
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    let mut found = false;
    while let Some(row) = rows.next()? {
        let col: String = row.get(1)?;
        if col == name {
            found = true;
            break;
        }
    }
    drop(rows);
    drop(stmt);
    if !found {
        conn.execute(
            &format!("ALTER TABLE {table} ADD COLUMN {name} {decl}"),
            [],
        )?;
    }
    Ok(())
}

pub fn with_conn<F, T>(f: F) -> AppResult<T>
where
    F: FnOnce(&Connection) -> AppResult<T>,
{
    let guard = DB
        .get()
        .ok_or_else(|| AppError::Other("db not initialized".into()))?
        .lock()
        // A panic inside one closure must not brick every later DB call: the
        // mutex stays usable (the poisoned state only poisons the guard).
        .unwrap_or_else(|e| e.into_inner());
    f(&guard)
}

fn seed_chains(conn: &Connection) -> AppResult<()> {
    // Insert missing defaults (INSERT OR IGNORE by chain_id UNIQUE) so new
    // default chains appear on existing installs without wiping user rows.
    for (name, chain_id, rpc, symbol, explorer) in schema::DEFAULT_CHAINS {
        conn.execute(
            "INSERT OR IGNORE INTO chains(name, chain_id, rpc_url, symbol, explorer, enabled)
             VALUES (?1, ?2, ?3, ?4, ?5, 1)",
            rusqlite::params![name, chain_id, rpc, symbol, explorer],
        )?;
    }
    // Refresh retired default RPCs only when the row still points at the
    // known-dead URL (user-customized endpoints are left alone).
    for (chain_id, retired) in schema::RETIRED_DEFAULT_RPCS {
        let default = schema::DEFAULT_CHAINS
            .iter()
            .find(|c| c.1 == *chain_id)
            .map(|c| c.2)
            .ok_or_else(|| AppError::Other(format!("no default for chain {chain_id}")))?;
        for old in *retired {
            conn.execute(
                "UPDATE chains SET rpc_url = ?1 WHERE chain_id = ?2 AND rpc_url = ?3",
                rusqlite::params![default, chain_id, old],
            )?;
        }
    }
    // One-time: disable former stock defaults no longer in DEFAULT_CHAINS so
    // existing installs match the curated set. Re-enable is free afterward.
    const PRUNE_KEY: &str = "chains.pruned_removed_defaults";
    let pruned: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [PRUNE_KEY], |r| r.get(0))
        .ok();
    if pruned.is_none() {
        for id in schema::REMOVED_DEFAULT_CHAIN_IDS {
            conn.execute(
                "UPDATE chains SET enabled = 0 WHERE chain_id = ?1 AND enabled != 0",
                [*id],
            )?;
        }
        conn.execute(
            "INSERT INTO meta(key, value) VALUES (?1, '1')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [PRUNE_KEY],
        )?;
    }
    // Repair any rpc_endpoints rows that were stored with `chains.id` (row PK)
    // instead of `chains.chain_id` (EVM chain ID).
    let _ = conn.execute(
        "UPDATE OR IGNORE rpc_endpoints
         SET chain_id = (SELECT c.chain_id FROM chains c WHERE c.id = rpc_endpoints.chain_id)
         WHERE chain_id NOT IN (SELECT chain_id FROM chains)
           AND chain_id IN (SELECT id FROM chains)",
        [],
    );
    Ok(())
}

/// `SystemTime::now().duration_since(UNIX_EPOCH)` with an honest fallback:
/// if the clock sits before 1970 we report *negative* milliseconds instead
/// of collapsing to epoch 0.  Epoch 0 would freeze every `scheduled_at` gate
/// (`0 < scheduled_at` never fires → queued mints silently stall forever).
fn millis_since_epoch(
    since: Result<std::time::Duration, std::time::SystemTimeError>,
) -> i64 {
    match since {
        Ok(d) => d.as_millis() as i64,
        Err(e) => -(e.duration().as_millis() as i64),
    }
}

pub fn now_ms() -> i64 {
    millis_since_epoch(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH))
}

pub fn meta_get(key: &str) -> AppResult<Option<String>> {
    with_conn(|conn| {
        let mut stmt = conn.prepare("SELECT value FROM meta WHERE key = ?1")?;
        let mut rows = stmt.query([key])?;
        match rows.next()? {
            Some(r) => Ok(r.get::<_, String>(0).ok()),
            None => Ok(None),
        }
    })
}

pub fn meta_set(key: &str, value: &str) -> AppResult<()> {
    with_conn(|conn| {
        conn.execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            rusqlite::params![key, value],
        )?;
        Ok(())
    })
}

/// Rows deleted by [`prune_old_data`], per table.
#[derive(Debug, Default, Clone, Copy, serde::Serialize)]
pub struct PruneReport {
    pub activity: u64,
    pub pnl_scans: u64,
    pub collection_scans: u64,
    pub eligibility: u64,
    pub nft_cache: u64,
}

/// Delete rows older than `retention_days` from append-only tables so the
/// database stops growing forever. Money trails — mint_tasks, fund_jobs,
/// fund_txs — are NEVER touched; those are the records that matter.
pub fn prune_old_data(retention_days: i64) -> AppResult<PruneReport> {
    let cutoff = now_ms() - retention_days.saturating_mul(86_400_000);
    with_conn(|conn| {
        let activity = conn
            .execute("DELETE FROM activity WHERE created_at < ?1", [cutoff])? as u64;
        let pnl_scans = conn
            .execute("DELETE FROM pnl_scans WHERE scanned_at < ?1", [cutoff])? as u64;
        let collection_scans = conn
            .execute(
                "DELETE FROM collection_pnl_scans WHERE scanned_at < ?1",
                [cutoff],
            )? as u64;
        let eligibility = conn
            .execute(
                "DELETE FROM eligibility_checks WHERE checked_at < ?1",
                [cutoff],
            )? as u64
            + conn.execute(
                "DELETE FROM eligibility_matrix WHERE checked_at < ?1",
                [cutoff],
            )? as u64;
        let nft_cache = conn
            .execute("DELETE FROM nft_cache WHERE fetched_at < ?1", [cutoff])? as u64;
        Ok(PruneReport {
            activity,
            pnl_scans,
            collection_scans,
            eligibility,
            nft_cache,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn init_creates_tables() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("aegis_test_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");
        // Use a fresh connection path unique per test; global OnceLock only allows one init per process,
        // so we only assert schema SQL applies cleanly on a local connection.
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(schema::SCHEMA).unwrap();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN
                 ('wallets','chains','activity','mint_tasks','eligibility_checks','nft_cache','api_keys','pnl_scans','wallet_groups','fund_jobs','fund_txs','provider_credentials','rpc_endpoints')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 13);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn migrates_legacy_api_keys_once() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("aegis_creds_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("creds.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(schema::SCHEMA).unwrap();
        conn.execute(
            "INSERT INTO api_keys(provider, key_enc, nonce, base_url)
             VALUES ('opensea', X'0102', X'0304', 'https://api.opensea.io')",
            [],
        )
        .unwrap();
        migrate_api_keys(&conn).unwrap();
        let (provider, base): (String, Option<String>) = conn
            .query_row(
                "SELECT provider, base_url FROM provider_credentials",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(provider, "opensea");
        assert_eq!(base.as_deref(), Some("https://api.opensea.io"));
        // Running again must not duplicate the row.
        migrate_api_keys(&conn).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM provider_credentials", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn seed_refreshes_retired_rpcs_keeps_custom() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("aegis_seed_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("seed.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(schema::SCHEMA).unwrap();
        // Simulate old install with retired defaults + one user override.
        conn.execute(
            "INSERT INTO chains(name, chain_id, rpc_url, symbol, explorer, enabled)
             VALUES ('Ethereum', 1, 'https://eth.llamarpc.com', 'ETH', NULL, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chains(name, chain_id, rpc_url, symbol, explorer, enabled)
             VALUES ('Optimism', 10, 'https://user-custom.example/rpc', 'OP', NULL, 1)",
            [],
        )
        .unwrap();
        seed_chains(&conn).unwrap();
        let eth_rpc: String = conn
            .query_row("SELECT rpc_url FROM chains WHERE chain_id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            eth_rpc,
            "https://ethereum-rpc.publicnode.com",
            "retired eth default should refresh"
        );
        let bsc_rpc: String = conn
            .query_row("SELECT rpc_url FROM chains WHERE chain_id = 56", [], |r| r.get(0))
            .unwrap();
        assert_eq!(bsc_rpc, "https://bsc.meowrpc.com");
        // Former default (Optimism) was pre-seeded with a custom RPC: kept,
        // but disabled by the one-time prune so only curated defaults show.
        let (op_rpc, op_enabled): (String, i64) = conn
            .query_row(
                "SELECT rpc_url, enabled FROM chains WHERE chain_id = 10",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(op_rpc, "https://user-custom.example/rpc", "custom RPC kept");
        assert_eq!(op_enabled, 0, "removed default disabled once");
        // All curated defaults present and enabled.
        let enabled: i64 = conn
            .query_row("SELECT COUNT(*) FROM chains WHERE enabled = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            enabled,
            schema::DEFAULT_CHAINS.len() as i64,
            "only curated defaults enabled"
        );
        // Re-running seed must not re-disable if the user re-enabled later.
        conn.execute("UPDATE chains SET enabled = 1 WHERE chain_id = 10", [])
            .unwrap();
        seed_chains(&conn).unwrap();
        let op_enabled2: i64 = conn
            .query_row("SELECT enabled FROM chains WHERE chain_id = 10", [], |r| r.get(0))
            .unwrap();
        assert_eq!(op_enabled2, 1, "prune is one-time only");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ensure_column_rejects_unsafe_identifiers_and_declarations() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(schema::SCHEMA).unwrap();
        assert!(ensure_column(&conn, "wallets; DROP TABLE wallets", "x", "TEXT").is_err());
        assert!(ensure_column(&conn, "wallets", "x--", "TEXT").is_err());
        assert!(ensure_column(&conn, "wallets", "x", "TEXT; DROP TABLE wallets").is_err());
        assert!(ensure_column(&conn, "wallets", "x", "TEXT -- comment").is_err());
    }
}

#[cfg(test)]
pub mod test_support {
    use std::sync::{Mutex, MutexGuard};

    /// Process-global lock for tests that touch the vault/DB singletons.
    ///
    /// The connection is a `OnceLock` (first init wins), so every test module
    /// shares one database even though each builds its own temp path. Two
    /// per-module locks still let a mint test and an e2e test run together and
    /// wipe each other's rows (`DELETE FROM mint_tasks` / `wallets`) — that was
    /// the `e2e_aegis_ui_hex_mode_raw_calldata` flake. One lock serializes all.
    pub fn serial_guard() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }
}
