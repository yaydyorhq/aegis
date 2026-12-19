//! Token swaps and WETH wrap/unwrap via Relay API (`https://api.relay.link`)
//! plus direct on-chain WETH9 fallback, executed on the durable task engine (`kind = "swap"`).

use crate::chain;
use crate::error::{AppError, AppResult};
use crate::instant_sell::{format_units, parse_decimal_units};
use crate::mint::{self, EnqueueArgs, MintTaskRow};
use crate::wallet_store;
use alloy::primitives::U256;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

pub const NATIVE_TOKEN_ADDRESS: &str = "0x0000000000000000000000000000000000000000";
const RELAY_API_URL: &str = "https://api.relay.link";
const BALANCE_OF_SELECTOR: &str = "70a08231";
const SYMBOL_SELECTOR: &str = "95d89b41";
const NAME_SELECTOR: &str = "06fdde03";
const DECIMALS_SELECTOR: &str = "313ce567";
const ERC20_APPROVE_SELECTOR: &str = "095ea7b3";
const WETH_DEPOSIT_SELECTOR: &str = "d0e30db0";
const WETH_WITHDRAW_SELECTOR: &str = "2e1a7d4d";

fn malformed(msg: impl Into<String>) -> AppError {
    AppError::Invalid(format!("swap: {}", msg.into()))
}

fn normalize_address(value: &str, label: &str) -> AppResult<String> {
    let a = value.trim();
    if a.len() != 42
        || !(a.starts_with("0x") || a.starts_with("0X"))
        || !a[2..].chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err(malformed(format!("{label} must be 0x + 40 hex chars")));
    }
    Ok(format!("0x{}", a[2..].to_ascii_lowercase()))
}

fn parse_u256_str(value: &str, label: &str) -> AppResult<U256> {
    let t = value.trim();
    let parsed = if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        U256::from_str_radix(hex, 16)
    } else {
        U256::from_str_radix(t, 10)
    };
    parsed.map_err(|_| malformed(format!("{label} is not a valid integer: {value}")))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SwapAsset {
    pub chain_id: i64,
    pub symbol: String,
    pub name: String,
    pub address: String,
    pub decimals: u32,
    pub is_native: bool,
    pub is_wrapped_native: bool,
}

pub fn wrapped_native_for_chain(
    chain_id: i64,
) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match chain_id {
        1 => (
            "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2",
            "WETH",
            "Wrapped Ether",
        ),
        8453 => (
            "0x4200000000000000000000000000000000000006",
            "WETH",
            "Wrapped Ether",
        ),
        4663 => (
            "0x0bd7d308f8e1639fab988df18a8011f41eacad73",
            "WETH",
            "Wrapped Ether",
        ),
        57073 => (
            "0x4200000000000000000000000000000000000006",
            "WETH",
            "Wrapped Ether",
        ),
        56 => (
            "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c",
            "WBNB",
            "Wrapped BNB",
        ),
        11155111 => (
            "0xfff9976782d46cc05630d1f6ebab18b2324d6b14",
            "WETH",
            "Wrapped Ether",
        ),
        _ => return None,
    })
}

pub fn curated_assets_for_chain(chain_id: i64, native_symbol: &str) -> Vec<SwapAsset> {
    let mut out = Vec::new();
    let sym = if native_symbol.trim().is_empty() {
        "ETH"
    } else {
        native_symbol.trim()
    };
    out.push(SwapAsset {
        chain_id,
        symbol: sym.to_string(),
        name: format!("Native {sym}"),
        address: NATIVE_TOKEN_ADDRESS.to_string(),
        decimals: 18,
        is_native: true,
        is_wrapped_native: false,
    });
    if let Some((addr, wsym, wname)) = wrapped_native_for_chain(chain_id) {
        out.push(SwapAsset {
            chain_id,
            symbol: wsym.to_string(),
            name: wname.to_string(),
            address: addr.to_string(),
            decimals: 18,
            is_native: false,
            is_wrapped_native: true,
        });
    }
    match chain_id {
        1 => {
            out.push(SwapAsset {
                chain_id,
                symbol: "USDG".into(),
                name: "Global Dollar".into(),
                address: "0xe343167631d89b6ffc58b88d6b7fb0228795491d".into(),
                decimals: 6,
                is_native: false,
                is_wrapped_native: false,
            });
            out.push(SwapAsset {
                chain_id,
                symbol: "USDC".into(),
                name: "USD Coin".into(),
                address: "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48".into(),
                decimals: 6,
                is_native: false,
                is_wrapped_native: false,
            });
            out.push(SwapAsset {
                chain_id,
                symbol: "USDT".into(),
                name: "Tether USD".into(),
                address: "0xdac17f958d2ee523a2206206994597c13d831ec7".into(),
                decimals: 6,
                is_native: false,
                is_wrapped_native: false,
            });
        }
        8453 => {
            out.push(SwapAsset {
                chain_id,
                symbol: "USDC".into(),
                name: "USD Coin".into(),
                address: "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913".into(),
                decimals: 6,
                is_native: false,
                is_wrapped_native: false,
            });
        }
        4663 => {
            out.push(SwapAsset {
                chain_id,
                symbol: "USDG".into(),
                name: "Global Dollar".into(),
                address: "0x5fc5360d0400a0fd4f2af552add042d716f1d168".into(),
                decimals: 6,
                is_native: false,
                is_wrapped_native: false,
            });
        }
        _ => {}
    }
    out
}

pub fn list_assets(chain_id: i64) -> AppResult<Vec<SwapAsset>> {
    let chains = chain::list_chains()?;
    let native_sym = chains
        .iter()
        .find(|c| c.chain_id == chain_id)
        .map(|c| c.symbol.as_str())
        .unwrap_or("ETH");
    Ok(curated_assets_for_chain(chain_id, native_sym))
}

fn decode_abi_or_bytes32_string(hex_data: &str) -> Option<String> {
    let raw = hex_data.trim_start_matches("0x");
    if raw.len() < 64 {
        return None;
    }
    let bytes = hex::decode(raw).ok()?;
    let payload = if bytes.len() == 32 {
        bytes.as_slice()
    } else {
        // A single dynamic return value must start at offset 32.
        if U256::from_be_slice(bytes.get(..32)?) != U256::from(32) {
            return None;
        }
        let len = usize::try_from(U256::from_be_slice(bytes.get(32..64)?)).ok()?;
        bytes.get(64..64usize.checked_add(len)?)?
    };
    let s = String::from_utf8_lossy(payload)
        .trim_matches('\0')
        .trim()
        .to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

pub async fn resolve_token(chain_id: i64, address: &str) -> AppResult<SwapAsset> {
    let clean = normalize_address(address, "token address")?;
    let curated = list_assets(chain_id)?;
    if let Some(found) = curated
        .into_iter()
        .find(|a| a.address.eq_ignore_ascii_case(&clean))
    {
        return Ok(found);
    }
    let chains = chain::list_chains()?;
    let chain_row = chains
        .into_iter()
        .find(|c| c.chain_id == chain_id)
        .ok_or_else(|| AppError::NotFound(format!("chain {chain_id}")))?;

    let code_resp = chain::rpc_call_chain(
        chain_id,
        &chain_row.rpc_url,
        "eth_getCode",
        json!([clean, "latest"]),
    )
    .await?;
    let code_hex = code_resp
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or("0x")
        .trim();
    let code_body = code_hex
        .strip_prefix("0x")
        .or_else(|| code_hex.strip_prefix("0X"))
        .unwrap_or(code_hex);
    if code_body.is_empty() || code_body.bytes().all(|b| b == b'0') {
        return Err(malformed(
            "token address has no contract bytecode on this chain",
        ));
    }

    let call_dec = json!({ "to": clean, "data": format!("0x{DECIMALS_SELECTOR}") });
    let dec_resp = chain::rpc_call_chain(
        chain_id,
        &chain_row.rpc_url,
        "eth_call",
        json!([call_dec, "latest"]),
    )
    .await?;
    let dec_raw = dec_resp
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or("0x");
    let dec_hex = dec_raw
        .strip_prefix("0x")
        .or_else(|| dec_raw.strip_prefix("0X"))
        .unwrap_or(dec_raw);
    let decimals = if dec_hex.len() == 64 {
        let val = U256::from_str_radix(dec_hex, 16)
            .map_err(|_| malformed("token decimals() returned invalid hex"))?;
        let d = u32::try_from(val)
            .map_err(|_| malformed("token decimals() out of range"))?;
        if d > 36 {
            return Err(malformed(format!("token decimals() too large: {d}")));
        }
        d
    } else if dec_hex.is_empty() {
        18
    } else {
        return Err(malformed("token decimals() returned malformed ABI word"));
    };

    let call_sym = json!({ "to": clean, "data": format!("0x{SYMBOL_SELECTOR}") });
    let sym = chain::rpc_call_chain(
        chain_id,
        &chain_row.rpc_url,
        "eth_call",
        json!([call_sym, "latest"]),
    )
    .await
    .ok()
    .and_then(|v| {
        v.get("result")
            .and_then(Value::as_str)
            .and_then(decode_abi_or_bytes32_string)
    })
    .unwrap_or_else(|| "ERC20".into());

    let call_name = json!({ "to": clean, "data": format!("0x{NAME_SELECTOR}") });
    let name = chain::rpc_call_chain(
        chain_id,
        &chain_row.rpc_url,
        "eth_call",
        json!([call_name, "latest"]),
    )
    .await
    .ok()
    .and_then(|v| {
        v.get("result")
            .and_then(Value::as_str)
            .and_then(decode_abi_or_bytes32_string)
    })
    .unwrap_or_else(|| sym.clone());

    let is_wrapped = wrapped_native_for_chain(chain_id)
        .map(|(w, _, _)| w.eq_ignore_ascii_case(&clean))
        .unwrap_or(false);

    Ok(SwapAsset {
        chain_id,
        symbol: sym,
        name,
        address: clean,
        decimals,
        is_native: false,
        is_wrapped_native: is_wrapped,
    })
}

#[derive(Clone, Debug, Serialize)]
pub struct WalletTokenBalance {
    pub wallet_id: i64,
    pub address: String,
    pub label: String,
    pub balance_wei: String,
    pub balance_display: String,
    pub native_wei: String,
    pub native_display: String,
}

pub async fn fetch_balances(
    chain_id: i64,
    token_address: &str,
    decimals: u32,
    wallet_ids: Vec<i64>,
) -> AppResult<Vec<WalletTokenBalance>> {
    let token_clean = normalize_address(token_address, "token")?;
    let chains = chain::list_chains()?;
    let chain_row = chains
        .into_iter()
        .find(|c| c.chain_id == chain_id)
        .ok_or_else(|| AppError::NotFound(format!("chain {chain_id}")))?;
    let is_native = token_clean == NATIVE_TOKEN_ADDRESS;

    let mut out = Vec::with_capacity(wallet_ids.len());
    for wid in wallet_ids {
        let w = wallet_store::get_wallet(wid)?;
        let addr_clean = normalize_address(&w.address, "wallet")?;
        let native_resp = chain::rpc_call_chain(
            chain_id,
            &chain_row.rpc_url,
            "eth_getBalance",
            json!([addr_clean, "latest"]),
        )
        .await?;
        let native_hex = native_resp
            .get("result")
            .and_then(Value::as_str)
            .ok_or_else(|| malformed("eth_getBalance missing result"))?;
        let native_u256 = parse_u256_str(native_hex, "native balance")?;
        let token_u256 = if is_native {
            native_u256
        } else {
            let data = format!("0x{BALANCE_OF_SELECTOR}{:0>64}", &addr_clean[2..]);
            let call = json!({ "to": token_clean, "data": data });
            let bal_resp = chain::rpc_call_chain(
                chain_id,
                &chain_row.rpc_url,
                "eth_call",
                json!([call, "latest"]),
            )
            .await?;
            let bal_hex = bal_resp
                .get("result")
                .and_then(Value::as_str)
                .ok_or_else(|| malformed("balanceOf missing result"))?;
            if bal_hex.trim() == "0x" {
                U256::ZERO
            } else {
                parse_u256_str(bal_hex, "balanceOf")?
            }
        };
        out.push(WalletTokenBalance {
            wallet_id: wid,
            address: addr_clean,
            label: w.label,
            balance_wei: token_u256.to_string(),
            balance_display: format_units(token_u256, decimals),
            native_wei: native_u256.to_string(),
            native_display: format_units(native_u256, 18),
        });
    }
    Ok(out)
}

pub fn build_weth_deposit_calldata() -> String {
    format!("0x{WETH_DEPOSIT_SELECTOR}")
}

pub fn build_weth_withdraw_calldata(amount_wei: U256) -> String {
    format!("0x{WETH_WITHDRAW_SELECTOR}{amount_wei:064x}")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SwapStepTx {
    pub step_id: String,
    pub request_id: Option<String>,
    pub from: String,
    pub to: String,
    pub data: String,
    pub value: String,
    pub chain_id: i64,
    pub gas_limit: Option<String>,
    pub max_fee_per_gas: Option<String>,
    pub max_priority_fee_per_gas: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SwapQuoteResult {
    pub operation: String,
    pub request_id: Option<String>,
    pub origin_chain_id: i64,
    pub destination_chain_id: i64,
    pub token_in: SwapAsset,
    pub token_out: SwapAsset,
    pub amount_in_wei: String,
    pub amount_in_display: String,
    pub amount_out_wei: String,
    pub amount_out_display: String,
    pub min_amount_out_wei: String,
    pub min_amount_out_display: String,
    pub rate: Option<String>,
    pub price_impact_pct: Option<String>,
    pub gas_fee_usd: Option<String>,
    pub relayer_fee_usd: Option<String>,
    pub steps: Vec<SwapStepTx>,
}

fn direct_wrap_unwrap_quote(
    wallet_address: &str,
    chain_id: i64,
    token_in: &SwapAsset,
    token_out: &SwapAsset,
    amount_in: U256,
) -> Option<SwapQuoteResult> {
    if token_in.is_native && token_out.is_wrapped_native {
        let amt_disp = format_units(amount_in, 18);
        return Some(SwapQuoteResult {
            operation: "wrap".into(),
            request_id: None,
            origin_chain_id: chain_id,
            destination_chain_id: chain_id,
            token_in: token_in.clone(),
            token_out: token_out.clone(),
            amount_in_wei: amount_in.to_string(),
            amount_in_display: amt_disp.clone(),
            amount_out_wei: amount_in.to_string(),
            amount_out_display: amt_disp.clone(),
            min_amount_out_wei: amount_in.to_string(),
            min_amount_out_display: amt_disp,
            rate: Some("1".into()),
            price_impact_pct: Some("0".into()),
            gas_fee_usd: None,
            relayer_fee_usd: Some("0".into()),
            steps: vec![SwapStepTx {
                step_id: "wrap".into(),
                request_id: None,
                from: wallet_address.to_string(),
                to: token_out.address.clone(),
                data: build_weth_deposit_calldata(),
                value: amount_in.to_string(),
                chain_id,
                gas_limit: None,
                max_fee_per_gas: None,
                max_priority_fee_per_gas: None,
            }],
        });
    }
    if token_in.is_wrapped_native && token_out.is_native {
        let amt_disp = format_units(amount_in, 18);
        return Some(SwapQuoteResult {
            operation: "unwrap".into(),
            request_id: None,
            origin_chain_id: chain_id,
            destination_chain_id: chain_id,
            token_in: token_in.clone(),
            token_out: token_out.clone(),
            amount_in_wei: amount_in.to_string(),
            amount_in_display: amt_disp.clone(),
            amount_out_wei: amount_in.to_string(),
            amount_out_display: amt_disp.clone(),
            min_amount_out_wei: amount_in.to_string(),
            min_amount_out_display: amt_disp,
            rate: Some("1".into()),
            price_impact_pct: Some("0".into()),
            gas_fee_usd: None,
            relayer_fee_usd: Some("0".into()),
            steps: vec![SwapStepTx {
                step_id: "unwrap".into(),
                request_id: None,
                from: wallet_address.to_string(),
                to: token_in.address.clone(),
                data: build_weth_withdraw_calldata(amount_in),
                value: "0".into(),
                chain_id,
                gas_limit: None,
                max_fee_per_gas: None,
                max_priority_fee_per_gas: None,
            }],
        });
    }
    None
}

fn swap_gas_reserve(is_max: bool, native: bool, reserve: Option<&str>) -> AppResult<U256> {
    if !is_max || !native {
        return Ok(U256::ZERO);
    }
    let value = reserve.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("0.0003");
    parse_decimal_units(value, 18)
}

// Pin independently of the quote. https://api.relay.link/chains (2026-12-18):
// contracts.v3/v3.2.approvalProxy and protocol.v2.depository for EVM chains.
fn trusted_relay_spender(chain: i64, spender: &str) -> bool {
    match chain {
        1 | 10 | 56 | 100 | 130 | 137 | 143 | 146 | 169 | 196 | 288 | 324 | 360 | 480
        | 747 | 988 | 999 | 1868 | 2020 | 2818 | 4217 | 4326 | 4663 | 5031 | 5042
        | 8453 | 9745 | 33139 | 34443 | 42018 | 42161 | 42220 | 43114 | 48900 | 57073
        | 60808 | 80094 | 97477 | 98866 | 99901 | 534352 | 685689 | 747474 | 7777777 => matches!(
            spender,
            "0xccc88a9d1b4ed6b0eaba998850414b24f1c315be"
                | "0x5567954cd026cebfe486062cb75848e0f1c12e58"
                | "0x4cd00e387622c35bddb9b4c962c136462338bc31"
        ),
        25 | 1088 | 5000 | 59144 => matches!(
            spender,
            "0x8754bc615047de01228a7527b712806a71a8dc9a"
                | "0xe4dfbd5e6784db1058124e2c87554c0591f0fb7b"
                | "0x59916da825d2d2ec1bf878d71c88826f6633ecca"
        ),
        _ => false,
    }
}

pub fn parse_relay_quote(
    payload: &Value,
    wallet_address: &str,
    origin_chain_id: i64,
    destination_chain_id: i64,
    token_in: &SwapAsset,
    token_out: &SwapAsset,
    amount_in: U256,
) -> AppResult<SwapQuoteResult> {
    let steps_arr = payload
        .get("steps")
        .and_then(Value::as_array)
        .ok_or_else(|| malformed("Relay quote contained no steps"))?;

    let mut steps = Vec::new();
    let mut primary_request_id = payload
        .get("requestId")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|s| !s.is_empty());
    let mut execute_steps = 0usize;
    let mut approve_steps = 0usize;
    let mut approved_spender = None;
    let mut native_value_total = U256::ZERO;

    for step in steps_arr {
        let step_obj = step
            .as_object()
            .ok_or_else(|| malformed("Relay step is not an object"))?;
        let kind = step_obj
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| malformed("Relay step kind is missing"))?;
        if kind != "transaction" {
            return Err(malformed(format!("unsupported Relay step kind: {kind}")));
        }
        let step_id = step_obj
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| malformed("Relay step id is missing"))?
            .to_string();
        let is_execute = match step_id.as_str() {
            "swap" | "deposit" => true,
            "approve" => {
                if execute_steps > 0 {
                    return Err(malformed(
                        "Relay approve step cannot appear after execute step",
                    ));
                }
                approve_steps += 1;
                if approve_steps > 1 {
                    return Err(malformed("Relay quote returned multiple approve steps"));
                }
                false
            }
            other => return Err(malformed(format!("unsupported Relay step: {other}"))),
        };
        if is_execute {
            execute_steps += 1;
        }
        let req_id = step_obj
            .get("requestId")
            .and_then(Value::as_str)
            .map(str::to_string)
            .filter(|s| !s.is_empty());
        if primary_request_id.is_none() && req_id.is_some() {
            primary_request_id = req_id.clone();
        }
        let items = step_obj
            .get("items")
            .and_then(Value::as_array)
            .ok_or_else(|| malformed("Relay step has no items"))?;
        if items.len() != 1 {
            return Err(malformed("Relay step must carry exactly one item"));
        }
        let item = &items[0];
        let data_obj = item
            .get("data")
            .and_then(Value::as_object)
            .ok_or_else(|| malformed("Relay step item has no calldata"))?;
        let from = normalize_address(
            data_obj
                .get("from")
                .and_then(Value::as_str)
                .unwrap_or(wallet_address),
            "step.from",
        )?;
        if !from.eq_ignore_ascii_case(wallet_address) {
            return Err(malformed(format!(
                "Relay step sender {from} does not match wallet {wallet_address}"
            )));
        }
        let to = normalize_address(
            data_obj
                .get("to")
                .and_then(Value::as_str)
                .ok_or_else(|| malformed("Relay step missing 'to' address"))?,
            "step.to",
        )?;
        let data_raw = data_obj
            .get("data")
            .and_then(Value::as_str)
            .unwrap_or("0x")
            .trim();
        let data_hex = data_raw
            .strip_prefix("0x")
            .or_else(|| data_raw.strip_prefix("0X"))
            .ok_or_else(|| malformed("Relay step calldata must be 0x-prefixed hex"))?;
        if !data_hex.len().is_multiple_of(2)
            || !data_hex.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Err(malformed("Relay step calldata is not valid even-length hex"));
        }
        let mut data = format!("0x{}", data_hex.to_ascii_lowercase());
        if to[2..].bytes().all(|b| b == b'0') {
            return Err(malformed("Relay step target cannot be the zero address"));
        }
        if is_execute && data[2..].starts_with(ERC20_APPROVE_SELECTOR) {
            return Err(malformed("Relay execute step cannot grant an approval"));
        }
        let value_raw = data_obj
            .get("value")
            .and_then(|v| {
                v.as_str()
                    .map(str::to_string)
                    .or_else(|| v.as_u64().map(|n| n.to_string()))
            })
            .unwrap_or_else(|| "0".into());
        let val_u256 = parse_u256_str(&value_raw, "step.value")?;
        if step_id == "approve" {
            if token_in.is_native {
                return Err(malformed("native token swap cannot require an approve step"));
            }
            if !to.eq_ignore_ascii_case(&token_in.address) {
                return Err(malformed(format!(
                    "Relay approve target {to} does not match input token {}",
                    token_in.address
                )));
            }
            if !val_u256.is_zero() {
                return Err(malformed("Relay approve step must not send native value"));
            }
            let body = &data[2..];
            if body.len() != 136
                || !body.starts_with(ERC20_APPROVE_SELECTOR)
                || !body[8..32].bytes().all(|b| b == b'0')
                || body[32..72].bytes().all(|b| b == b'0')
            {
                return Err(malformed(
                    "Relay approve calldata is not valid ERC-20 approve(address,uint256)",
                ));
            }
            let allowance = U256::from_str_radix(&body[72..], 16)
                .map_err(|_| malformed("invalid Relay approve amount"))?;
            let spender = format!("0x{}", &body[32..72]);
            if !trusted_relay_spender(origin_chain_id, &spender) {
                return Err(malformed("unverified Relay approval spender"));
            }
            if allowance < amount_in || amount_in.is_zero() {
                return Err(malformed("Relay approval does not cover the exact input"));
            }
            approved_spender = Some(spender);
            // Never queue a buffered or unlimited allowance.
            data.replace_range(74.., &format!("{amount_in:064x}"));
        } else if approved_spender.as_ref().is_some_and(|spender| spender != &to) {
            return Err(malformed("Relay execution target differs from approved spender"));
        }
        if token_in.is_native {
            native_value_total = native_value_total
                .checked_add(val_u256)
                .ok_or_else(|| malformed("Relay step native value overflow"))?;
            if native_value_total > amount_in {
                return Err(malformed(
                    "Relay step native value exceeds the requested input amount",
                ));
            }
        } else if !val_u256.is_zero() {
            return Err(malformed(
                "ERC-20 input swap step must not attach native value",
            ));
        }
        let step_chain = data_obj
            .get("chainId")
            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
            .unwrap_or(origin_chain_id);
        if step_chain != origin_chain_id {
            return Err(malformed(format!(
                "Relay step chainId {step_chain} does not match origin chain {origin_chain_id}"
            )));
        }
        let gas_limit = match data_obj.get("gas") {
            Some(Value::String(s)) if !s.trim().is_empty() => {
                let parsed = parse_u256_str(s, "step.gas")?;
                let gl = u64::try_from(parsed)
                    .map_err(|_| malformed("Relay step gas limit exceeds u64"))?;
                Some(gl.to_string())
            }
            Some(Value::Number(n)) => n.as_u64().map(|g| g.to_string()),
            _ => None,
        };
        let max_fee_per_gas = data_obj.get("maxFeePerGas").and_then(|v| {
            v.as_str()
                .map(str::to_string)
                .or_else(|| v.as_u64().map(|n| n.to_string()))
        });
        let max_priority_fee_per_gas = data_obj.get("maxPriorityFeePerGas").and_then(|v| {
            v.as_str()
                .map(str::to_string)
                .or_else(|| v.as_u64().map(|n| n.to_string()))
        });

        steps.push(SwapStepTx {
            step_id: step_id.clone(),
            request_id: req_id.clone(),
            from,
            to,
            data,
            value: val_u256.to_string(),
            chain_id: step_chain,
            gas_limit,
            max_fee_per_gas,
            max_priority_fee_per_gas,
        });
    }

    if execute_steps != 1 {
        return Err(malformed(format!(
            "unsupported Relay step layout: {execute_steps} transaction(s) to send"
        )));
    }
    if steps.is_empty() {
        return Err(malformed("Relay quote returned no executable step items"));
    }
    if token_in.is_native && native_value_total != amount_in {
        return Err(malformed(
            "Relay quote must attach the exact native input value",
        ));
    }

    let details = payload
        .get("details")
        .and_then(Value::as_object)
        .ok_or_else(|| malformed("Relay quote is missing details"))?;
    let operation = details
        .get("operation")
        .and_then(Value::as_str)
        .ok_or_else(|| malformed("Relay quote is missing operation"))?;
    if !matches!(operation, "wrap" | "unwrap" | "swap") {
        return Err(malformed(format!(
            "unsupported Relay operation: {operation}"
        )));
    }
    let operation = operation.to_string();

    for (field, token, chain) in [
        ("currencyIn", token_in, origin_chain_id),
        ("currencyOut", token_out, destination_chain_id),
    ] {
        let currency = details
            .get(field)
            .and_then(|v| v.get("currency"))
            .ok_or_else(|| malformed(format!("Relay quote is missing {field}.currency")))?;
        let address = currency.get("address").and_then(Value::as_str);
        let chain_id = currency
            .get("chainId")
            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()));
        if !address.is_some_and(|a| a.eq_ignore_ascii_case(&token.address))
            || chain_id != Some(chain)
        {
            return Err(malformed(format!("missing or mismatched Relay {field} address or chain")));
        }
    }
    // A larger allowance may be normalized, but a different trade amount
    // would describe a different swap. Some routes omit this optional field.
    if let Some(raw) = details["currencyIn"].get("amount") {
        let amount = raw.as_str().ok_or_else(|| malformed("invalid Relay currencyIn amount"))?;
        if parse_u256_str(amount, "amountIn")? != amount_in {
            return Err(malformed("Relay currencyIn amount differs from the requested input"));
        }
    }
    let cur_out = &details["currencyOut"];
    let amount_out_u256 = parse_u256_str(
        cur_out
            .get("amount")
            .and_then(Value::as_str)
            .ok_or_else(|| malformed("Relay quote is missing amountOut"))?,
        "amountOut",
    )?;
    let min_out_u256 = parse_u256_str(
        cur_out
            .get("minimumAmount")
            .and_then(Value::as_str)
            .ok_or_else(|| malformed("Relay quote is missing minimumAmount"))?,
        "minimumAmount",
    )?;
    if min_out_u256.is_zero() || min_out_u256 > amount_out_u256 {
        return Err(malformed("Relay minimumAmount must be positive and at most amountOut"));
    }

    let rate = details.get("rate").and_then(|v| {
        v.as_str()
            .map(str::to_string)
            .or_else(|| v.as_f64().map(|f| format!("{f:.6}")))
    });
    let price_impact_pct = details
        .get("totalImpact")
        .and_then(|t| t.get("percent"))
        .and_then(|v| {
            v.as_str()
                .map(str::to_string)
                .or_else(|| v.as_f64().map(|f| format!("{f:.2}")))
        });
    let fees = payload.get("fees").and_then(Value::as_object);
    let gas_fee_usd = fees
        .and_then(|f| f.get("gas"))
        .and_then(|g| g.get("amountUsd"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let relayer_fee_usd = fees
        .and_then(|f| f.get("relayer"))
        .and_then(|r| r.get("amountUsd"))
        .and_then(Value::as_str)
        .map(str::to_string);

    Ok(SwapQuoteResult {
        operation,
        request_id: primary_request_id,
        origin_chain_id,
        destination_chain_id,
        token_in: token_in.clone(),
        token_out: token_out.clone(),
        amount_in_wei: amount_in.to_string(),
        amount_in_display: format_units(amount_in, token_in.decimals),
        amount_out_wei: amount_out_u256.to_string(),
        amount_out_display: format_units(amount_out_u256, token_out.decimals),
        min_amount_out_wei: min_out_u256.to_string(),
        min_amount_out_display: format_units(min_out_u256, token_out.decimals),
        rate,
        price_impact_pct,
        gas_fee_usd,
        relayer_fee_usd,
        steps,
    })
}

pub async fn fetch_quote(
    wallet_id: i64,
    origin_chain_id: i64,
    destination_chain_id: Option<i64>,
    token_in_address: &str,
    token_out_address: &str,
    amount: &str,
    slippage_bps: Option<u32>,
) -> AppResult<SwapQuoteResult> {
    let dest_chain = destination_chain_id.unwrap_or(origin_chain_id);
    let token_in = resolve_token(origin_chain_id, token_in_address).await?;
    let token_out = resolve_token(dest_chain, token_out_address).await?;
    fetch_quote_with_assets(
        wallet_id,
        origin_chain_id,
        dest_chain,
        &token_in,
        &token_out,
        amount,
        slippage_bps,
    )
    .await
}

async fn fetch_quote_with_assets(
    wallet_id: i64,
    origin_chain_id: i64,
    dest_chain: i64,
    token_in: &SwapAsset,
    token_out: &SwapAsset,
    amount: &str,
    slippage_bps: Option<u32>,
) -> AppResult<SwapQuoteResult> {
    let wallet = wallet_store::get_wallet(wallet_id)?;
    let user_addr = normalize_address(&wallet.address, "wallet")?;
    request_relay_quote(user_addr, origin_chain_id, dest_chain, token_in, token_out, amount, slippage_bps).await
}

async fn request_relay_quote(
    user_addr: String,
    origin_chain_id: i64,
    dest_chain: i64,
    token_in: &SwapAsset,
    token_out: &SwapAsset,
    amount: &str,
    slippage_bps: Option<u32>,
) -> AppResult<SwapQuoteResult> {
    if origin_chain_id == dest_chain && token_in.address.eq_ignore_ascii_case(&token_out.address) {
        return Err(malformed("select two different tokens to swap"));
    }
    let amount_in = parse_decimal_units(amount, token_in.decimals)?;
    if amount_in.is_zero() {
        return Err(malformed("amount must be greater than zero"));
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("Aegis/0.2")
        .build()
        .map_err(|e| AppError::Other(format!("http client: {e}")))?;

    let mut body = json!({
        "user": user_addr,
        "recipient": user_addr,
        "refundTo": user_addr,
        "originChainId": origin_chain_id,
        "destinationChainId": dest_chain,
        "originCurrency": token_in.address,
        "destinationCurrency": token_out.address,
        "amount": amount_in.to_string(),
        "tradeType": "EXACT_INPUT",
    });
    if let Some(bps) = slippage_bps.filter(|&b| b > 0) {
        body["slippageTolerance"] = json!(bps.to_string());
    }

    let resp = client
        .post(format!("{RELAY_API_URL}/quote/v2"))
        .json(&body)
        .send()
        .await;

    match resp {
        Ok(r) if r.status().is_success() => {
            let payload: Value = r
                .json()
                .await
                .map_err(|e| malformed(format!("Relay response decode failed: {e}")))?;
            parse_relay_quote(
                &payload,
                &user_addr,
                origin_chain_id,
                dest_chain,
                token_in,
                token_out,
                amount_in,
            )
        }
        Ok(r) => {
            let status = r.status().as_u16();
            let err_text = r.text().await.unwrap_or_default();
            if origin_chain_id == dest_chain {
                if let Some(local) = direct_wrap_unwrap_quote(
                    &user_addr,
                    origin_chain_id,
                    token_in,
                    token_out,
                    amount_in,
                ) {
                    return Ok(local);
                }
            }
            let detail = serde_json::from_str::<Value>(&err_text)
                .ok()
                .and_then(|v| {
                    v.get("message")
                        .or_else(|| v.get("error"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| err_text.chars().take(200).collect());
            Err(malformed(format!("Relay HTTP {status}: {detail}")))
        }
        Err(e) => {
            if origin_chain_id == dest_chain {
                if let Some(local) = direct_wrap_unwrap_quote(
                    &user_addr,
                    origin_chain_id,
                    token_in,
                    token_out,
                    amount_in,
                ) {
                    return Ok(local);
                }
            }
            Err(malformed(format!("Relay transport error: {e}")))
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SwapWalletRunResult {
    pub wallet_id: i64,
    pub address: String,
    pub label: String,
    pub operation: String,
    pub amount_in_display: String,
    pub amount_out_display: String,
    pub request_id: Option<String>,
    pub ok: bool,
    pub task_ids: Vec<i64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SwapBatchResult {
    pub queued_wallets: usize,
    pub failed_wallets: usize,
    pub results: Vec<SwapWalletRunResult>,
    pub tasks: Vec<MintTaskRow>,
}

#[allow(clippy::too_many_arguments)]
pub async fn enqueue_swaps(
    wallet_ids: Vec<i64>,
    origin_chain_id: i64,
    destination_chain_id: Option<i64>,
    token_in_address: String,
    token_out_address: String,
    amount_mode: String,
    amount: String,
    slippage_bps: Option<u32>,
    gas_reserve_eth: Option<String>,
    rpc_endpoints: Option<Vec<String>>,
) -> AppResult<SwapBatchResult> {
    if !crate::vault::is_unlocked()? {
        return Err(AppError::VaultLocked);
    }
    let mut uniq_wallets = Vec::with_capacity(wallet_ids.len());
    for wid in wallet_ids {
        if !uniq_wallets.contains(&wid) {
            uniq_wallets.push(wid);
        }
    }
    if uniq_wallets.is_empty() {
        return Err(malformed("select at least one wallet"));
    }
    let dest_chain = destination_chain_id.unwrap_or(origin_chain_id);
    let token_in = resolve_token(origin_chain_id, &token_in_address).await?;
    let token_out = resolve_token(dest_chain, &token_out_address).await?;
    if origin_chain_id == dest_chain && token_in.address.eq_ignore_ascii_case(&token_out.address) {
        return Err(malformed("select two different tokens to swap"));
    }
    let is_max = amount_mode.trim().eq_ignore_ascii_case("max");
    let gas_reserve = swap_gas_reserve(is_max, token_in.is_native, gas_reserve_eth.as_deref())?;

    let balances = if is_max {
        fetch_balances(
            origin_chain_id,
            &token_in.address,
            token_in.decimals,
            uniq_wallets.clone(),
        )
        .await?
    } else {
        Vec::new()
    };

    let mut results = Vec::with_capacity(uniq_wallets.len());
    let mut tasks = Vec::new();
    let mut queued_wallets = 0usize;
    let mut failed_wallets = 0usize;

    for wid in uniq_wallets {
        let w = wallet_store::get_wallet(wid)?;
        let wallet_amount = if is_max {
            let bal_row = balances.iter().find(|b| b.wallet_id == wid);
            let bal_u256 = bal_row
                .and_then(|b| parse_u256_str(&b.balance_wei, "balance").ok())
                .unwrap_or(U256::ZERO);
            let spendable = if token_in.is_native {
                bal_u256.saturating_sub(gas_reserve)
            } else {
                bal_u256
            };
            if spendable.is_zero() {
                failed_wallets += 1;
                results.push(SwapWalletRunResult {
                    wallet_id: wid,
                    address: w.address,
                    label: w.label,
                    operation: "swap".into(),
                    amount_in_display: "0".into(),
                    amount_out_display: "0".into(),
                    request_id: None,
                    ok: false,
                    task_ids: Vec::new(),
                    error: Some("insufficient spendable balance after gas reserve".into()),
                });
                continue;
            }
            format_units(spendable, token_in.decimals)
        } else {
            amount.clone()
        };

        let quote_res = fetch_quote_with_assets(
            wid,
            origin_chain_id,
            dest_chain,
            &token_in,
            &token_out,
            &wallet_amount,
            slippage_bps,
        )
        .await;

        match quote_res {
            Ok(quote) => {
                let batch = quote.steps.iter().map(|step| EnqueueArgs {
                    wallet_id: wid,
                    chain_id: step.chain_id,
                    contract: step.to.clone(),
                    quantity: 1,
                    value_wei: Some(step.value.clone()),
                    function_name: Some(format!("{}:{}", quote.operation, step.step_id)),
                    parameters: quote.request_id.clone().or_else(|| step.request_id.clone()),
                    is_hex: true,
                    calldata: Some(step.data.clone()),
                    gas_limit: step.gas_limit.clone(),
                    mode: Some("execute".into()),
                    rpc_endpoints: rpc_endpoints.clone(),
                    ..Default::default()
                }).collect();
                let wallet_tasks = mint::enqueue_batch(batch, "pending", "swap");
                if let Err(err) = wallet_tasks {
                    failed_wallets += 1;
                    results.push(SwapWalletRunResult {
                        wallet_id: wid,
                        address: w.address,
                        label: w.label,
                        operation: quote.operation,
                        amount_in_display: format!(
                            "{} {}",
                            quote.amount_in_display, token_in.symbol
                        ),
                        amount_out_display: format!(
                            "{} {}",
                            quote.amount_out_display, token_out.symbol
                        ),
                        request_id: quote.request_id,
                        ok: false,
                        task_ids: Vec::new(),
                        error: Some(err.to_string()),
                    });
                } else if let Ok(wallet_tasks) = wallet_tasks {
                    let wallet_task_ids: Vec<i64> = wallet_tasks.iter().map(|t| t.id).collect();
                    tasks.extend(wallet_tasks);
                    queued_wallets += 1;
                    results.push(SwapWalletRunResult {
                        wallet_id: wid,
                        address: w.address,
                        label: w.label,
                        operation: quote.operation,
                        amount_in_display: format!(
                            "{} {}",
                            quote.amount_in_display, token_in.symbol
                        ),
                        amount_out_display: format!(
                            "{} {}",
                            quote.amount_out_display, token_out.symbol
                        ),
                        request_id: quote.request_id,
                        ok: true,
                        task_ids: wallet_task_ids,
                        error: None,
                    });
                }
            }
            Err(e) => {
                failed_wallets += 1;
                results.push(SwapWalletRunResult {
                    wallet_id: wid,
                    address: w.address,
                    label: w.label,
                    operation: "swap".into(),
                    amount_in_display: format!("{wallet_amount} {}", token_in.symbol),
                    amount_out_display: "0".into(),
                    request_id: None,
                    ok: false,
                    task_ids: Vec::new(),
                    error: Some(e.to_string()),
                });
            }
        }
    }

    wallet_store::log_activity(
        "swap.enqueue",
        &format!(
            "Swap {} → {}: {queued_wallets} wallet(s) queued, {failed_wallets} failed",
            token_in.symbol, token_out.symbol
        ),
        None,
        failed_wallets == 0,
    );

    Ok(SwapBatchResult {
        queued_wallets,
        failed_wallets,
        results,
        tasks,
    })
}

#[derive(Clone, Debug, Serialize)]
pub struct RelayIntentStatus {
    pub request_id: String,
    pub status: String,
    pub details: Option<String>,
    pub tx_hashes: Vec<String>,
}

pub async fn poll_relay_status(request_id: &str) -> AppResult<RelayIntentStatus> {
    let req_id = request_id.trim();
    if req_id.is_empty() {
        return Err(malformed("requestId is empty"));
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("Aegis/0.2")
        .build()
        .map_err(|e| AppError::Other(format!("http client: {e}")))?;
    let resp = client
        .get(format!("{RELAY_API_URL}/intents/status/v3"))
        .query(&[("requestId", req_id)])
        .send()
        .await
        .map_err(|e| malformed(format!("Relay status error: {e}")))?;
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        let snippet: String = text.chars().take(160).collect();
        return Err(malformed(format!("Relay status HTTP {code}: {snippet}")));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| malformed(format!("Relay status decode: {e}")))?;
    let status = body
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let details = body
        .get("details")
        .and_then(Value::as_str)
        .map(str::to_string);
    let tx_hashes = body
        .get("txHashes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Ok(RelayIntentStatus {
        request_id: req_id.to_string(),
        status,
        details,
        tx_hashes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_string_rejects_bad_offsets_and_overflowing_lengths() {
        let decode = |offset: U256, len: U256| {
            decode_abi_or_bytes32_string(&format!("0x{offset:064x}{len:064x}414243"))
        };
        let offset = U256::from(32);
        assert_eq!(decode(offset, U256::from(3)).as_deref(), Some("ABC"));
        assert!(decode(U256::MAX, U256::from(3)).is_none());
        for len in [U256::MAX, U256::from(usize::MAX), U256::from(4)] {
            assert!(decode(offset, len).is_none());
        }
        assert_eq!(decode_abi_or_bytes32_string(&format!("414243{}", "00".repeat(29))).as_deref(), Some("ABC"));
    }

    #[test]
    fn builds_weth_deposit_and_withdraw_calldata() {
        assert_eq!(build_weth_deposit_calldata(), "0xd0e30db0");
        let wd = build_weth_withdraw_calldata(U256::from(1_000_000_000_000_000_000u64));
        assert_eq!(
            wd,
            "0x2e1a7d4d0000000000000000000000000000000000000000000000000de0b6b3a7640000"
        );
    }

    #[test]
    fn parses_relay_quote_and_validates_sender_and_value() {
        let wallet = "0x1111111111111111111111111111111111111111";
        let assets = curated_assets_for_chain(4663, "ETH");
        let eth = assets.iter().find(|a| a.is_native).unwrap();
        let usdg = assets.iter().find(|a| a.symbol == "USDG").unwrap();
        let amount_in = parse_decimal_units("0.5", 18).unwrap();

        let payload = json!({
            "steps": [{
                "kind": "transaction",
                "id": "swap",
                "requestId": "0xreq123",
                "items": [{
                    "data": {
                        "from": wallet,
                        "to": "0x2222222222222222222222222222222222222222",
                        "data": "0xabcdef",
                        "value": amount_in.to_string(),
                        "chainId": 4663,
                        "gas": "210000"
                    }
                }]
            }],
            "details": {
                "operation": "swap",
                "rate": "2500.12",
                "totalImpact": { "percent": "-0.12" },
                "currencyIn": { "currency": { "address": eth.address, "chainId": 4663 } },
                "currencyOut": {
                    "currency": { "address": usdg.address, "chainId": 4663 },
                    "amount": "1250060000",
                    "minimumAmount": "1243809700"
                }
            },
            "fees": {
                "gas": { "amountUsd": "0.02" },
                "relayer": { "amountUsd": "0.00" }
            }
        });

        let quote = parse_relay_quote(&payload, wallet, 4663, 4663, eth, usdg, amount_in).unwrap();
        assert_eq!(quote.operation, "swap");
        assert_eq!(quote.request_id.as_deref(), Some("0xreq123"));
        assert_eq!(quote.amount_in_display, "0.5");
        assert_eq!(quote.amount_out_display, "1250.06");
        assert_eq!(quote.min_amount_out_display, "1243.8097");
        assert_eq!(quote.steps.len(), 1);
        let mut partial = payload.clone();
        partial["steps"][0]["items"][0]["data"]["value"] = json!("1");
        assert!(parse_relay_quote(&partial, wallet, 4663, 4663, eth, usdg, amount_in).is_err());
        for minimum in ["0", "1250060001"] {
            let mut bad = payload.clone();
            bad["details"]["currencyOut"]["minimumAmount"] = json!(minimum);
            assert!(parse_relay_quote(&bad, wallet, 4663, 4663, eth, usdg, amount_in).is_err());
        }
    }

    #[test]
    fn parses_cross_chain_deposit_and_prefers_root_request_id() {
        let wallet = "0x1111111111111111111111111111111111111111";
        let eth = curated_assets_for_chain(1, "ETH")
            .into_iter()
            .find(|a| a.is_native)
            .unwrap();
        let usdc = curated_assets_for_chain(8453, "ETH")
            .into_iter()
            .find(|a| a.symbol == "USDC")
            .unwrap();
        let amount_in = parse_decimal_units("0.001", 18).unwrap();

        let payload = json!({
            "requestId": "0xroot",
            "steps": [{
                "kind": "transaction",
                "id": "deposit",
                "requestId": "0xstep",
                "items": [{
                    "data": {
                        "from": wallet,
                        "to": "0x2222222222222222222222222222222222222222",
                        "data": "0xabcdef",
                        "value": amount_in.to_string(),
                        "chainId": 1
                    }
                }]
            }],
            "details": {
                "operation": "swap",
                "currencyIn": { "currency": { "address": eth.address, "chainId": 1 } },
                "currencyOut": {
                    "currency": { "address": usdc.address, "chainId": 8453 },
                    "amount": "1991169",
                    "minimumAmount": "1924664"
                }
            }
        });

        let quote =
            parse_relay_quote(&payload, wallet, 1, 8453, &eth, &usdc, amount_in).unwrap();
        assert_eq!(quote.operation, "swap");
        assert_eq!(quote.request_id.as_deref(), Some("0xroot"));
        assert_eq!(quote.origin_chain_id, 1);
        assert_eq!(quote.destination_chain_id, 8453);
        assert_eq!(quote.amount_out_display, "1.991169");
        assert_eq!(quote.steps[0].step_id, "deposit");
        assert_eq!(quote.steps[0].chain_id, 1);
        assert_eq!(quote.steps[0].value, amount_in.to_string());
    }

    #[test]
    fn rejects_multiple_execute_steps() {
        let wallet = "0x1111111111111111111111111111111111111111";
        let assets = curated_assets_for_chain(4663, "ETH");
        let usdg = assets.iter().find(|a| a.symbol == "USDG").unwrap();
        let amount_in = parse_decimal_units("1", 6).unwrap();
        let step = json!({
            "kind": "transaction",
            "id": "swap",
            "items": [{
                "data": {
                    "from": wallet,
                    "to": "0x2222222222222222222222222222222222222222",
                    "data": "0xabcdef",
                    "value": "0",
                    "chainId": 4663
                }
            }]
        });
        let payload = json!({
            "steps": [step.clone(), step],
            "details": {
                "operation": "swap",
                "currencyOut": {
                    "amount": "1000000",
                    "minimumAmount": "990000"
                }
            }
        });
        let err = parse_relay_quote(&payload, wallet, 4663, 4663, usdg, usdg, amount_in)
            .expect_err("two execute steps must be rejected");
        assert!(err.to_string().contains("unsupported Relay step layout"));
    }

    #[test]
    fn direct_wrap_and_unwrap_quotes_match_1_to_1() {
        let wallet = "0x1111111111111111111111111111111111111111";
        let assets = curated_assets_for_chain(1, "ETH");
        let eth = assets.iter().find(|a| a.is_native).unwrap();
        let weth = assets.iter().find(|a| a.is_wrapped_native).unwrap();
        let amt = parse_decimal_units("1.25", 18).unwrap();

        let wrap_q = direct_wrap_unwrap_quote(wallet, 1, eth, weth, amt).unwrap();
        assert_eq!(wrap_q.operation, "wrap");
        assert_eq!(wrap_q.steps[0].data, "0xd0e30db0");
        assert_eq!(wrap_q.steps[0].value, amt.to_string());

        let unwrap_q = direct_wrap_unwrap_quote(wallet, 1, weth, eth, amt).unwrap();
        assert_eq!(unwrap_q.operation, "unwrap");
        assert!(unwrap_q.steps[0].data.starts_with("0x2e1a7d4d"));
        assert_eq!(unwrap_q.steps[0].value, "0");
    }

    #[test]
    fn only_native_max_parses_gas_reserve() {
        for (max, native) in [(false, true), (true, false), (false, false)] {
            assert_eq!(swap_gas_reserve(max, native, Some("bad")).unwrap(), U256::ZERO);
        }
        assert!(swap_gas_reserve(true, true, Some("bad")).is_err());
        assert_eq!(swap_gas_reserve(true, true, None).unwrap(), U256::from(300000000000000u64));
    }

    /// Exercise real provider responses without loading any wallet, signing,
    /// or enqueueing a transaction. Keep network access opt-in for CI.
    #[tokio::test]
    #[ignore = "requires the public Relay quote service"]
    async fn live_relay_base_usdc_approval() {
        let wallet = "0x1111111111111111111111111111111111111111";
        let base = curated_assets_for_chain(8453, "ETH");
        let usdc = base.iter().find(|a| a.symbol == "USDC").unwrap();
        for destination in [8453, 1] {
            let assets = curated_assets_for_chain(destination, "ETH");
            let eth = assets.iter().find(|a| a.is_native).unwrap();
            let quote = request_relay_quote(
                wallet.to_string(), 8453, destination, usdc, eth, "100", None,
            ).await.unwrap();
            assert_eq!(quote.amount_in_wei, "100000000");
            assert_eq!(quote.steps.len(), 2);
            let approval = &quote.steps[0];
            assert_eq!(approval.step_id, "approve");
            assert_eq!(&approval.data[34..74], &quote.steps[1].to[2..]);
            assert_eq!(&approval.data[74..], format!("{:064x}", 100_000_000u64));
        }
    }

    #[test]
    fn validates_approve_step_and_normalizes_hex_gas_limit() {
        let wallet = "0x1111111111111111111111111111111111111111";
        let assets = curated_assets_for_chain(8453, "ETH");
        let usdc = assets.iter().find(|a| a.symbol == "USDC").unwrap();
        let eth = assets.iter().find(|a| a.is_native).unwrap();
        let amount_in = parse_decimal_units("100", 6).unwrap();
        let approve_cd = format!(
            "0x{ERC20_APPROVE_SELECTOR}{:0>64}{:064x}",
            "5567954cd026cebfe486062cb75848e0f1c12e58",
            amount_in
        );
        let payload = json!({
            "requestId": "0xreq_approve",
            "steps": [
                {
                    "kind": "transaction",
                    "id": "approve",
                    "items": [{
                        "data": {
                            "from": wallet,
                            "to": usdc.address,
                            "data": approve_cd,
                            "value": "0",
                            "chainId": 8453,
                            "gas": "0x11170"
                        }
                    }]
                },
                {
                    "kind": "transaction",
                    "id": "swap",
                    "items": [{
                        "data": {
                            "from": wallet,
                            "to": "0x5567954cd026cebfe486062cb75848e0f1c12e58",
                            "data": "0xabcdef",
                            "value": "0",
                            "chainId": 8453,
                            "gas": "0x33450"
                        }
                    }]
                }
            ],
            "details": {
                "operation": "swap",
                "currencyIn": { "currency": { "address": usdc.address, "chainId": 8453 }, "amount": "100000000" },
                "currencyOut": {
                    "currency": { "address": eth.address, "chainId": 8453 },
                    "amount": "50000000000000000",
                    "minimumAmount": "49500000000000000"
                }
            }
        });
        let q = parse_relay_quote(&payload, wallet, 8453, 8453, usdc, eth, amount_in).unwrap();
        assert_eq!(q.steps.len(), 2);
        assert_eq!(q.steps[0].gas_limit.as_deref(), Some("70000"));
        assert_eq!(q.steps[1].gas_limit.as_deref(), Some("210000"));

        let mut unlimited = payload.clone();
        unlimited["steps"][0]["items"][0]["data"]["data"] =
            json!(format!("{}{}", &approve_cd[..74], "f".repeat(64)));
        let parse = |v: &Value| parse_relay_quote(v, wallet, 8453, 8453, usdc, eth, amount_in);
        assert_eq!(parse(&unlimited).unwrap().steps[0].data, approve_cd);
        let mut wrong_amount = unlimited.clone();
        wrong_amount["details"]["currencyIn"]["amount"] = json!("100000001");
        assert!(parse(&wrong_amount).is_err());
        for amount in [amount_in - U256::from(1), amount_in + U256::from(1)] {
            let mut adjusted = payload.clone();
            adjusted["steps"][0]["items"][0]["data"]["data"] =
                json!(format!("{}{amount:064x}", &approve_cd[..74]));
            if amount < amount_in {
                assert!(parse(&adjusted).is_err());
            } else {
                assert_eq!(parse(&adjusted).unwrap().steps[0].data, approve_cd);
            }
        }
        for field in ["currencyIn", "currencyOut"] {
            for (path, key) in [
                ("/details".to_string(), field),
                (format!("/details/{field}"), "currency"),
                (format!("/details/{field}/currency"), "address"),
                (format!("/details/{field}/currency"), "chainId"),
            ] {
                let mut missing = payload.clone();
                let parent = missing.pointer_mut(&path).unwrap().as_object_mut().unwrap();
                assert!(parent.remove(key).is_some());
                assert!(parse(&missing).is_err());
            }
            for (key, wrong) in [("chainId", json!(1)), ("address", json!(wallet))] {
                let mut mismatch = payload.clone();
                mismatch["details"][field]["currency"][key] = wrong;
                assert!(parse(&mismatch).is_err());
            }
        }
        let mut wrong = payload.clone();
        wrong["steps"][1]["items"][0]["data"]["to"] = json!(wallet);
        assert!(parse(&wrong).is_err());
        wrong["steps"][0]["items"][0]["data"]["data"] =
            json!(format!("{}{}{}", &approve_cd[..34], &wallet[2..], &approve_cd[74..]));
        assert!(parse(&wrong).is_err());
        assert!(!trusted_relay_spender(25, "0x5567954cd026cebfe486062cb75848e0f1c12e58"));
        assert!(trusted_relay_spender(8453, "0x4cd00e387622c35bddb9b4c962c136462338bc31"));

        let mut disguised = payload.clone();
        disguised["steps"][1]["items"][0]["data"]["data"] = json!(approve_cd);
        assert!(parse_relay_quote(&disguised, wallet, 8453, 8453, usdc, eth, amount_in).is_err());

        // Reject approve targeting a different token contract
        let mut wrong_to = payload.clone();
        wrong_to["steps"][0]["items"][0]["data"]["to"] =
            json!("0x9999999999999999999999999999999999999999");
        assert!(parse_relay_quote(&wrong_to, wallet, 8453, 8453, usdc, eth, amount_in).is_err());

        // Reject approve with non-approve selector
        let mut bad_sel = payload.clone();
        bad_sel["steps"][0]["items"][0]["data"]["data"] = json!("0xa9059cbb");
        assert!(parse_relay_quote(&bad_sel, wallet, 8453, 8453, usdc, eth, amount_in).is_err());

        // Reject currencyOut mismatch
        let mut wrong_out = payload.clone();
        wrong_out["details"]["currencyOut"]["currency"]["address"] =
            json!("0x9999999999999999999999999999999999999999");
        assert!(parse_relay_quote(&wrong_out, wallet, 8453, 8453, usdc, eth, amount_in).is_err());
    }
}
