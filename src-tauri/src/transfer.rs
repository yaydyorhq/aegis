//! NFT transfers on the durable mint-task engine.
//!
//! A transfer is just a pre-encoded `safeTransferFrom(address,address,uint256)`
//! call queued with `kind = "transfer"`. The existing scheduler owns nonce
//! allocation, fee estimation, broadcast, receipt polling, fee bumps and
//! recovery — this module only validates the cached NFT rows and builds the
//! calldata.

use crate::error::{AppError, AppResult};
use crate::mint::{self, EnqueueArgs, MintTaskRow};
use crate::wallet_store;
use alloy::primitives::U256;
use std::collections::{HashMap, HashSet};

/// `safeTransferFrom(address,address,uint256)` — ERC-721.
pub const ERC721_SAFE_TRANSFER_SELECTOR: &str = "42842e0e";
/// `safeTransferFrom(address,address,uint256,uint256,bytes)` — ERC-1155.
pub const ERC1155_SAFE_TRANSFER_SELECTOR: &str = "f242432a";

#[allow(dead_code)]
const SUPPORTS_INTERFACE_SELECTOR: &str = "01ffc9a7";
#[allow(dead_code)]
const ERC721_INTERFACE_ID: &str = "80ac58cd";
#[allow(dead_code)]
const ERC1155_INTERFACE_ID: &str = "d9b67a26";

fn normalize_address(value: &str, label: &str) -> AppResult<String> {
    let a = value.trim();
    if a.len() != 42 || !a.starts_with("0x") || !a[2..].chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(AppError::Invalid(format!(
            "{label} must be 0x + 40 hex chars"
        )));
    }
    Ok(a[2..].to_lowercase())
}

fn pad_address(value: &str, label: &str) -> AppResult<String> {
    let a = normalize_address(value, label)?;
    if a.chars().all(|c| c == '0') {
        return Err(AppError::Invalid(format!(
            "{label} cannot be the zero address"
        )));
    }
    Ok(format!("{a:0>64}"))
}

fn parse_token_id(value: &str) -> AppResult<U256> {
    let t = value.trim();
    let parsed = if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        U256::from_str_radix(hex, 16)
    } else {
        U256::from_str_radix(t, 10)
    };
    parsed.map_err(|_| AppError::Invalid(format!("invalid token_id: {value}")))
}

/// Build ERC-721 `safeTransferFrom(from,to,tokenId)` calldata.
pub fn build_erc721_transfer_calldata(from: &str, to: &str, token_id: &str) -> AppResult<String> {
    let from_pad = pad_address(from, "from")?;
    let to_pad = pad_address(to, "to")?;
    let token = parse_token_id(token_id)?;
    Ok(format!(
        "0x{ERC721_SAFE_TRANSFER_SELECTOR}{from_pad}{to_pad}{token:064x}"
    ))
}

/// Build ERC-1155 `safeTransferFrom(from,to,id,amount,data)` calldata with empty `bytes`.
pub fn build_erc1155_transfer_calldata(
    from: &str,
    to: &str,
    token_id: &str,
    amount: u64,
) -> AppResult<String> {
    if amount == 0 {
        return Err(AppError::Invalid("ERC-1155 amount must be >= 1".into()));
    }
    let from_pad = pad_address(from, "from")?;
    let to_pad = pad_address(to, "to")?;
    let token = parse_token_id(token_id)?;
    let amt = U256::from(amount);
    // 5 head slots (5 * 32 = 0xa0) then empty bytes length (0)
    let data_offset = format!("{:064x}", 5 * 32);
    let data_len = format!("{:064x}", 0);
    Ok(format!(
        "0x{ERC1155_SAFE_TRANSFER_SELECTOR}{from_pad}{to_pad}{token:064x}{amt:064x}{data_offset}{data_len}"
    ))
}

/// Probe ERC-165 `supportsInterface` on `contract` to determine `"erc721"` vs `"erc1155"`.
#[allow(dead_code)]
pub async fn detect_token_standard(rpc_url: &str, contract: &str) -> AppResult<String> {
    for (iface, label) in [
        (ERC1155_INTERFACE_ID, "erc1155"),
        (ERC721_INTERFACE_ID, "erc721"),
    ] {
        let data = format!("0x{SUPPORTS_INTERFACE_SELECTOR}{iface:0<64}");
        let call = serde_json::json!({ "to": contract, "data": data });
        if let Ok(v) =
            crate::chain::rpc_call(rpc_url, "eth_call", serde_json::json!([call, "latest"])).await
        {
            let hex = v
                .get("result")
                .and_then(|r| r.as_str())
                .unwrap_or("0x")
                .trim_start_matches("0x");
            if hex.len() >= 64 && hex[..64].ends_with('1') {
                return Ok(label.into());
            }
        }
    }
    Ok("erc721".into())
}

pub(crate) struct CachedNft {
    pub wallet_id: i64,
    pub chain_id: i64,
    pub contract: String,
    pub token_id: String,
    pub standard: String,
    pub quantity: i64,
}

pub(crate) fn load_cached_nfts(ids: &[i64]) -> AppResult<HashMap<i64, CachedNft>> {
    let mut uniq: Vec<i64> = ids.to_vec();
    uniq.sort_unstable();
    uniq.dedup();
    if uniq.is_empty() {
        return Err(AppError::Invalid("select at least one NFT".into()));
    }
    if uniq.len() > 500 {
        return Err(AppError::Invalid(
            "at most 500 NFTs per batch".into(),
        ));
    }
    let placeholders = std::iter::repeat_n("?", uniq.len())
        .collect::<Vec<_>>()
        .join(",");
    crate::db::with_conn(|conn| {
        let mut stmt = conn.prepare(&format!(
            "SELECT id, wallet_id, chain_id, contract, token_id, standard, quantity
             FROM nft_cache WHERE id IN ({placeholders})"
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(uniq.iter()), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?
                    .unwrap_or_else(|| "erc721".into()),
                r.get::<_, Option<i64>>(6)?.unwrap_or(1).max(1),
            ))
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let (id, wallet_id, chain_id, contract, token_id, standard, quantity) = row?;
            let wallet_id = wallet_id.ok_or_else(|| {
                AppError::Invalid(format!(
                    "NFT #{id} was scanned without a wallet — rescan it from a wallet first"
                ))
            })?;
            out.insert(
                id,
                CachedNft {
                    wallet_id,
                    chain_id,
                    contract,
                    token_id,
                    standard,
                    quantity,
                },
            );
        }
        for id in &uniq {
            if !out.contains_key(id) {
                return Err(AppError::NotFound(format!("cached NFT #{id}")));
            }
        }
        Ok(out)
    })
}

/// Queue one `safeTransferFrom` task per cached NFT (ERC-721 or ERC-1155).
///
/// All rows are validated before the first insert, so a bad item cannot leave
/// half a batch queued.
#[allow(dead_code)]
pub fn enqueue_transfers(
    item_ids: Vec<i64>,
    to: &str,
    rpc_endpoints: Option<Vec<String>>,
) -> AppResult<Vec<MintTaskRow>> {
    enqueue_transfers_with_amounts(item_ids, to, None, rpc_endpoints)
}

pub fn enqueue_transfers_with_amounts(
    item_ids: Vec<i64>,
    to: &str,
    amounts: Option<HashMap<i64, u64>>,
    rpc_endpoints: Option<Vec<String>>,
) -> AppResult<Vec<MintTaskRow>> {
    if !crate::vault::is_unlocked()? {
        return Err(AppError::VaultLocked);
    }
    pad_address(to, "destination")?;
    let to_clean = normalize_address(to, "destination")?;

    if let Some(list) = &rpc_endpoints {
        if list.iter().any(|u| {
            let t = u.trim();
            !(t.starts_with("http://") || t.starts_with("https://"))
        }) {
            return Err(AppError::Invalid("rpc endpoints must be http(s)".into()));
        }
    }

    let mut unique_ids = Vec::with_capacity(item_ids.len());
    let mut seen = HashSet::new();
    for id in item_ids {
        if seen.insert(id) {
            unique_ids.push(id);
        }
    }
    let cached = load_cached_nfts(&unique_ids)?;

    struct Prepared {
        wallet_id: i64,
        chain_id: i64,
        contract: String,
        quantity: i64,
        calldata: String,
    }
    let mut prepared = Vec::with_capacity(unique_ids.len());
    for id in &unique_ids {
        let nft = cached
            .get(id)
            .ok_or_else(|| AppError::NotFound(format!("cached NFT #{id}")))?;
        let wallet = wallet_store::get_wallet(nft.wallet_id)?;
        if normalize_address(&wallet.address, "wallet address")? == to_clean {
            return Err(AppError::Invalid(format!(
                "NFT #{id} is already in the destination wallet"
            )));
        }
        let is_erc1155 = nft.standard.eq_ignore_ascii_case("erc1155");
        let requested_amt = amounts
            .as_ref()
            .and_then(|m| m.get(id).copied())
            .unwrap_or(1);
        let (calldata, qty) = if is_erc1155 {
            let max_qty = u64::try_from(nft.quantity.max(1)).unwrap_or(1);
            if requested_amt == 0 || requested_amt > max_qty {
                return Err(AppError::Invalid(format!(
                    "NFT #{id} amount must be between 1 and {max_qty}"
                )));
            }
            (
                build_erc1155_transfer_calldata(&wallet.address, to, &nft.token_id, requested_amt)?,
                i64::try_from(requested_amt).unwrap_or(1),
            )
        } else {
            (
                build_erc721_transfer_calldata(&wallet.address, to, &nft.token_id)?,
                1,
            )
        };
        prepared.push(Prepared {
            wallet_id: nft.wallet_id,
            chain_id: nft.chain_id,
            contract: nft.contract.clone(),
            quantity: qty,
            calldata,
        });
    }

    let mut batch = Vec::with_capacity(prepared.len());
    for p in prepared {
        let args = EnqueueArgs {
            wallet_id: p.wallet_id,
            chain_id: p.chain_id,
            contract: p.contract,
            quantity: p.quantity,
            value_wei: Some("0".into()),
            is_hex: true,
            calldata: Some(p.calldata),
            mode: Some("execute".into()),
            rpc_endpoints: rpc_endpoints.clone(),
            ..Default::default()
        };
        batch.push(args);
    }
    let out = mint::enqueue_batch(batch, "pending", "transfer")?;
    wallet_store::log_activity(
        "transfer.enqueue",
        &format!("Queued {} NFT transfer(s) to {to}", out.len()),
        None,
        true,
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_safe_transfer_calldata() {
        let cd = build_erc721_transfer_calldata(
            "0x1111111111111111111111111111111111111111",
            "0x2222222222222222222222222222222222222222",
            "42",
        )
        .unwrap();
        assert_eq!(
            cd,
            "0x42842e0e\
             0000000000000000000000001111111111111111111111111111111111111111\
             0000000000000000000000002222222222222222222222222222222222222222\
             000000000000000000000000000000000000000000000000000000000000002a"
        );
    }

    #[test]
    fn accepts_hex_token_id() {
        let a = build_erc721_transfer_calldata(
            "0x1111111111111111111111111111111111111111",
            "0x2222222222222222222222222222222222222222",
            "0x2a",
        )
        .unwrap();
        let b = build_erc721_transfer_calldata(
            "0x1111111111111111111111111111111111111111",
            "0x2222222222222222222222222222222222222222",
            "42",
        )
        .unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn enqueue_uses_transfer_kind_and_hides_from_mint_list() {
        let _serial = crate::db::test_support::serial_guard();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("aegis_transfer_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = crate::db::init(&dir.join("t.db"));
        let _ = crate::db::with_conn(|conn| {
            conn.execute("DELETE FROM mint_tasks", [])?;
            conn.execute("DELETE FROM nft_cache", [])?;
            conn.execute("DELETE FROM wallets", [])?;
            Ok(())
        });
        if !crate::vault::is_unlocked().unwrap_or(false) {
            for pass in ["test-pass-123", "correct-horse-1", "aegis-e2e-pass"] {
                if crate::vault::unlock_or_create(pass).is_ok() {
                    break;
                }
            }
        }
        assert!(crate::vault::is_unlocked().unwrap());

        let label = format!("transfer-w-{nanos}");
        let w = crate::wallet_store::create_wallet(&label, None).unwrap();
        let nft_id = crate::db::with_conn(|conn| {
            conn.execute(
                "INSERT INTO nft_cache(wallet_id, chain_id, contract, token_id, fetched_at)
                 VALUES (?1, 8453, ?2, '7', ?3)",
                rusqlite::params![
                    w.id,
                    "0x0000000000000000000000000000000000000002",
                    crate::db::now_ms()
                ],
            )?;
            Ok(conn.last_insert_rowid())
        })
        .unwrap();

        let rows = enqueue_transfers(
            vec![nft_id],
            "0x2222222222222222222222222222222222222222",
            None,
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, "transfer");
        assert_eq!(rows[0].wallet_id, Some(w.id));
        assert_eq!(rows[0].chain_id, 8453);
        assert!(rows[0]
            .calldata
            .as_deref()
            .unwrap()
            .starts_with("0x42842e0e"));
        assert!(crate::mint::list_transfer_tasks()
            .unwrap()
            .iter()
            .any(|t| t.id == rows[0].id));
        assert!(!crate::mint::list_tasks()
            .unwrap()
            .iter()
            .any(|t| t.id == rows[0].id));
        assert!(crate::mint::count_runnable().unwrap() >= 1);
    }

    #[test]
    fn rejects_bad_addresses_and_token_ids() {
        assert!(build_erc721_transfer_calldata(
            "0x1234",
            "0x2222222222222222222222222222222222222222",
            "1"
        )
        .is_err());
        assert!(build_erc721_transfer_calldata(
            "0x1111111111111111111111111111111111111111",
            "0x0000000000000000000000000000000000000000",
            "1"
        )
        .is_err());
        assert!(build_erc721_transfer_calldata(
            "0x1111111111111111111111111111111111111111",
            "0x2222222222222222222222222222222222222222",
            "not-a-number"
        )
        .is_err());
    }

    #[test]
    fn builds_erc1155_safe_transfer_calldata() {
        let cd = build_erc1155_transfer_calldata(
            "0x1111111111111111111111111111111111111111",
            "0x2222222222222222222222222222222222222222",
            "42",
            3,
        )
        .unwrap();
        assert_eq!(
            cd,
            "0xf242432a\
             0000000000000000000000001111111111111111111111111111111111111111\
             0000000000000000000000002222222222222222222222222222222222222222\
             000000000000000000000000000000000000000000000000000000000000002a\
             0000000000000000000000000000000000000000000000000000000000000003\
             00000000000000000000000000000000000000000000000000000000000000a0\
             0000000000000000000000000000000000000000000000000000000000000000"
        );
        assert!(build_erc1155_transfer_calldata(
            "0x1111111111111111111111111111111111111111",
            "0x2222222222222222222222222222222222222222",
            "42",
            0,
        )
        .is_err());
    }
}

