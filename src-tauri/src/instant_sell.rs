//! OpenSea Instant Sell: fetch active collection offers, plan greedy offer-ladder
//! assignments across held NFTs, check/queue Seaport conduit operator approvals,
//! and build/enqueue `fulfillAdvancedOrder` transactions on the durable task engine.

use crate::chain;
use crate::error::{AppError, AppResult};
use crate::listing::{CollectionListingInfo, PlannedApproval};
use crate::mint::{self, EnqueueArgs, MintTaskRow};
use crate::opensea::OpenSeaClient;
use crate::seaport::{self, ConsiderationItem, OfferItem, OrderComponents};
use crate::transfer;
use crate::wallet_store;
use alloy::primitives::{keccak256, Address, B256, U256};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

#[cfg(test)]
pub const SEAPORT_V16_ADDRESS: &str = seaport::SEAPORT_V16_ADDRESS;
const MAX_CURRENCY_DECIMALS: u32 = 36;
const ZERO_BYTES32: &str = "0x0000000000000000000000000000000000000000000000000000000000000000";
const SET_APPROVAL_FOR_ALL_SELECTOR: &str = "a22cb465";
const IS_APPROVED_FOR_ALL_SELECTOR: &str = "e985e9c5";
const FULFILL_ADVANCED_ORDER_SIG: &str = "fulfillAdvancedOrder(((address,address,(uint8,address,uint256,uint256,uint256)[],(uint8,address,uint256,uint256,uint256,address)[],uint8,uint256,uint256,bytes32,uint256,bytes32,uint256),uint120,uint120,bytes,bytes),(uint256,uint8,uint256,uint256,bytes32[])[],bytes32,address)";

fn malformed(msg: impl Into<String>) -> AppError {
    AppError::Invalid(format!("instant_sell: {}", msg.into()))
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

fn normalize_bytes32(value: &str, label: &str) -> AppResult<String> {
    let b = value.trim();
    if b.len() != 66
        || !(b.starts_with("0x") || b.starts_with("0X"))
        || !b[2..].chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err(malformed(format!("{label} must be 0x + 64 hex chars")));
    }
    Ok(format!("0x{}", b[2..].to_ascii_lowercase()))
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

fn parse_u256_val(value: &Value, label: &str) -> AppResult<U256> {
    match value {
        Value::String(s) => parse_u256_str(s, label),
        Value::Number(n) => n
            .as_u64()
            .map(U256::from)
            .ok_or_else(|| malformed(format!("{label} is not a valid integer"))),
        _ => Err(malformed(format!("{label} is missing or not an integer"))),
    }
}

pub fn parse_decimal_units(input: &str, decimals: u32) -> AppResult<U256> {
    if decimals > MAX_CURRENCY_DECIMALS {
        return Err(malformed("currency decimals out of range"));
    }
    let s = input.trim();
    if s.is_empty() {
        return Ok(U256::ZERO);
    }
    if s.len() > 96 || s.matches('.').count() > 1 {
        return Err(malformed("price is invalid"));
    }
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    if !whole.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) {
        return Err(malformed("price must be a decimal number"));
    }
    if whole.is_empty() && frac.is_empty() {
        return Ok(U256::ZERO);
    }
    if frac.len() > decimals as usize {
        return Err(malformed(format!(
            "price has more than {decimals} decimal places"
        )));
    }
    let mut digits = String::with_capacity(whole.len() + decimals as usize + 1);
    digits.push_str(if whole.is_empty() { "0" } else { whole });
    digits.push_str(frac);
    digits.extend(std::iter::repeat_n('0', decimals as usize - frac.len()));
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        return Ok(U256::ZERO);
    }
    U256::from_str_radix(trimmed, 10).map_err(|_| malformed("price is too large"))
}

pub fn format_units(value: U256, decimals: u32) -> String {
    if decimals == 0 || decimals > MAX_CURRENCY_DECIMALS {
        return value.to_string();
    }
    let base = U256::from(10u64).pow(U256::from(decimals));
    let whole = value / base;
    let frac = value % base;
    if frac.is_zero() {
        return whole.to_string();
    }
    let frac_s = frac.to_string();
    let padded = format!("{}{}", "0".repeat(decimals as usize - frac_s.len()), frac_s);
    let trimmed = padded.trim_end_matches('0');
    if trimmed.is_empty() {
        whole.to_string()
    } else {
        format!("{whole}.{trimmed}")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferEconomics {
    pub currency: String,
    pub nft_contract: String,
    pub units: u64,
    pub gross_wei: U256,
    pub fee_wei: U256,
    pub net_wei: U256,
}

/// Inspect Seaport `OrderComponents` for a collection offer (buyer offers ERC-20/native,
/// receives NFT in consideration) and compute per-NFT gross, fee, and net wei.
pub fn offer_economics(parameters: &OrderComponents) -> Option<OfferEconomics> {
    let mut currency: Option<String> = None;
    let mut nft_contract: Option<String> = None;
    let mut units: Option<U256> = None;
    let mut gross_total = U256::ZERO;
    let mut fee_total = U256::ZERO;

    for item in &parameters.offer {
        if item.item_type != 0 && item.item_type != 1 {
            return None;
        }
        let start = parse_u256_str(&item.start_amount, "startAmount").ok()?;
        let end = parse_u256_str(&item.end_amount, "endAmount").ok()?;
        if start != end || start.is_zero() {
            return None;
        }
        let token = normalize_address(&item.token, "offer token").ok()?;
        if let Some(cur) = &currency {
            if cur != &token {
                return None;
            }
        } else {
            currency = Some(token);
        }
        gross_total = gross_total.checked_add(start)?;
    }

    let currency = currency?;
    if gross_total.is_zero() {
        return None;
    }

    for item in &parameters.consideration {
        let start = parse_u256_str(&item.start_amount, "startAmount").ok()?;
        let end = parse_u256_str(&item.end_amount, "endAmount").ok()?;
        if start != end {
            return None;
        }
        if item.item_type >= 2 && item.item_type <= 5 {
            if item.item_type != 4 && item.item_type != 5 {
                return None;
            }
            if parse_u256_str(&item.identifier_or_criteria, "identifierOrCriteria").ok()?
                != U256::ZERO
            {
                return None;
            }
            if nft_contract.is_some() || start.is_zero() {
                return None;
            }
            nft_contract = Some(normalize_address(&item.token, "nft token").ok()?);
            units = Some(start);
            continue;
        }
        if item.item_type != 0 && item.item_type != 1 {
            return None;
        }
        if start.is_zero() {
            continue;
        }
        let token = normalize_address(&item.token, "consideration token").ok()?;
        if token != currency {
            return None;
        }
        let recipient = normalize_address(&item.recipient, "recipient").ok()?;
        if recipient == "0x0000000000000000000000000000000000000000" {
            return None;
        }
        fee_total = fee_total.checked_add(start)?;
    }

    let nft_contract = nft_contract?;
    let units = units?;
    if units.is_zero() {
        return None;
    }
    if gross_total <= fee_total {
        return None;
    }
    let units_u64 = u64::try_from(units).ok()?;
    let gross_wei = gross_total / units;
    // Seaport rounds consideration items UP on partial fills so fee recipients
    // are never short-changed; mirror ceiling rounding here so displayed seller
    // net payout is never overstated.
    let fee_wei = fee_total
        .checked_add(units - U256::from(1u64))
        .map(|n| n / units)?;
    if gross_wei.is_zero() || gross_wei <= fee_wei {
        return None;
    }
    let net_wei = gross_wei - fee_wei;

    Some(OfferEconomics {
        currency,
        nft_contract,
        units: units_u64,
        gross_wei,
        fee_wei,
        net_wei,
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CollectionOffer {
    pub order_hash: String,
    pub chain: String,
    pub protocol_address: String,
    pub offerer: String,
    pub conduit_key: String,
    pub salt: String,
    pub start_time: i64,
    pub end_time: i64,
    pub remaining_quantity: u64,
    pub currency: String,
    pub currency_symbol: String,
    pub currency_decimals: u32,
    pub nft_contract: String,
    pub gross_wei: String,
    pub fee_wei: String,
    pub net_wei: String,
    pub gross_display: String,
    pub fee_display: String,
    pub net_display: String,
}

fn is_collection_wide_criteria(criteria: &Value, expected_slug: &str) -> bool {
    let Some(obj) = criteria.as_object() else {
        return false;
    };
    if let Some(slug) = obj
        .get("collection")
        .and_then(|c| c.get("slug"))
        .and_then(Value::as_str)
    {
        if !slug.eq_ignore_ascii_case(expected_slug) {
            return false;
        }
    }
    if obj.get("trait").is_some_and(|v| !v.is_null()) {
        return false;
    }
    if obj
        .get("traits")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
    {
        return false;
    }
    if obj
        .get("numeric_traits")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
    {
        return false;
    }
    if obj.get("encoded_token_ids").is_some_and(|v| {
        v.as_str().is_some_and(|s| !s.is_empty() && s != "*")
            || v.as_array().is_some_and(|a| !a.is_empty())
    }) {
        return false;
    }
    true
}

pub fn assemble_offer_book(
    raw_offers: &[Value],
    slug: &str,
    expected_chain: &str,
    expected_contract: &str,
    now_sec: i64,
) -> Vec<CollectionOffer> {
    let mut by_hash: HashMap<String, CollectionOffer> = HashMap::new();
    let expected_contract_norm = match normalize_address(expected_contract, "contract") {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };

    for raw in raw_offers {
        let Some(obj) = raw.as_object() else {
            continue;
        };
        let status = obj
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("ACTIVE");
        if !status.eq_ignore_ascii_case("ACTIVE") {
            continue;
        }
        let Some(criteria) = obj.get("criteria") else {
            continue;
        };
        if !is_collection_wide_criteria(criteria, slug) {
            continue;
        }
        let Ok(order_hash) = obj
            .get("order_hash")
            .and_then(Value::as_str)
            .ok_or(())
            .and_then(|s| normalize_bytes32(s, "order_hash").map_err(|_| ()))
        else {
            continue;
        };
        if by_hash.contains_key(&order_hash) {
            continue;
        }
        let chain = obj
            .get("chain")
            .and_then(Value::as_str)
            .unwrap_or(expected_chain);
        if !chain.eq_ignore_ascii_case(expected_chain) {
            continue;
        }
        let Ok(protocol_address) = obj
            .get("protocol_address")
            .and_then(Value::as_str)
            .ok_or(())
            .and_then(|s| normalize_address(s, "protocol_address").map_err(|_| ()))
        else {
            continue;
        };
        if !seaport::is_canonical_seaport(&protocol_address) {
            continue;
        }
        let Some(params_val) = obj.get("protocol_data").and_then(|p| p.get("parameters")) else {
            continue;
        };
        let Ok(parameters) = seaport::parse_order_components(params_val) else {
            continue;
        };
        let Ok(offerer) = normalize_address(&parameters.offerer, "offerer") else {
            continue;
        };
        let Ok(conduit_key) = normalize_bytes32(&parameters.conduit_key, "conduitKey") else {
            continue;
        };
        let Ok(start_u256) = parse_u256_str(&parameters.start_time, "startTime") else {
            continue;
        };
        let Ok(end_u256) = parse_u256_str(&parameters.end_time, "endTime") else {
            continue;
        };
        let start_time = i64::try_from(u64::try_from(start_u256).unwrap_or(0)).unwrap_or(0);
        let end_time = i64::try_from(u64::try_from(end_u256).unwrap_or(0)).unwrap_or(0);
        if start_time > now_sec || end_time <= now_sec {
            continue;
        }
        let Some(econ) = offer_economics(&parameters) else {
            continue;
        };
        if econ.nft_contract != expected_contract_norm {
            continue;
        }
        let rem_qty = obj
            .get("remaining_quantity")
            .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
            .unwrap_or(econ.units)
            .min(econ.units);
        if rem_qty == 0 {
            continue;
        }
        let Some(price_obj) = obj
            .get("price_per_item")
            .filter(|v| v.is_object())
            .or_else(|| obj.get("price"))
        else {
            continue;
        };
        let Some(currency_symbol) = price_obj
            .get("currency")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(currency_decimals) = price_obj
            .get("decimals")
            .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&d| d <= MAX_CURRENCY_DECIMALS)
        else {
            continue;
        };
        let currency_symbol = currency_symbol.to_string();

        by_hash.insert(
            order_hash.clone(),
            CollectionOffer {
                order_hash,
                chain: chain.to_ascii_lowercase(),
                protocol_address,
                offerer,
                conduit_key,
                salt: parameters.salt.clone(),
                start_time,
                end_time,
                remaining_quantity: rem_qty,
                currency: econ.currency,
                currency_symbol,
                currency_decimals,
                nft_contract: econ.nft_contract,
                gross_wei: econ.gross_wei.to_string(),
                fee_wei: econ.fee_wei.to_string(),
                net_wei: econ.net_wei.to_string(),
                gross_display: format_units(econ.gross_wei, currency_decimals),
                fee_display: format_units(econ.fee_wei, currency_decimals),
                net_display: format_units(econ.net_wei, currency_decimals),
            },
        );
    }

    let mut offers: Vec<CollectionOffer> = by_hash.into_values().collect();
    offers.sort_by(|a, b| {
        let a_net = parse_u256_str(&a.net_wei, "net").unwrap_or(U256::ZERO);
        let b_net = parse_u256_str(&b.net_wei, "net").unwrap_or(U256::ZERO);
        let a_gross = parse_u256_str(&a.gross_wei, "gross").unwrap_or(U256::ZERO);
        let b_gross = parse_u256_str(&b.gross_wei, "gross").unwrap_or(U256::ZERO);
        b_net
            .cmp(&a_net)
            .then_with(|| b_gross.cmp(&a_gross))
            .then_with(|| b.end_time.cmp(&a.end_time))
            .then_with(|| a.order_hash.cmp(&b.order_hash))
    });
    offers
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlannedInstantSale {
    pub item_id: i64,
    pub wallet_id: i64,
    pub address: String,
    pub label: String,
    pub chain_id: i64,
    pub chain: String,
    pub contract: String,
    pub token_id: String,
    pub offer_hash: String,
    pub protocol_address: String,
    pub offerer: String,
    pub conduit_key: String,
    pub fulfiller_conduit_key: String,
    #[serde(skip)]
    approved_operator: Option<String>,
    pub salt: String,
    pub currency: String,
    pub currency_symbol: String,
    pub currency_decimals: u32,
    pub gross_wei: String,
    pub fee_wei: String,
    pub net_wei: String,
    pub gross_display: String,
    pub fee_display: String,
    pub net_display: String,
    pub end_time: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SkippedInstantSale {
    pub item_id: i64,
    pub wallet_id: i64,
    pub address: String,
    pub token_id: String,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct InstantSellPlan {
    pub collection: CollectionListingInfo,
    pub min_price_wei: String,
    pub min_price_display: String,
    pub total_gross_wei: String,
    pub total_fee_wei: String,
    pub total_net_wei: String,
    pub total_gross_display: String,
    pub total_fee_display: String,
    pub total_net_display: String,
    pub offers: Vec<CollectionOffer>,
    pub sales: Vec<PlannedInstantSale>,
    pub skipped: Vec<SkippedInstantSale>,
    pub approvals: Vec<PlannedApproval>,
}

pub struct HoldingCandidate {
    pub item_id: i64,
    pub wallet_id: i64,
    pub address: String,
    pub label: String,
    pub chain_id: i64,
    pub contract: String,
    pub token_id: String,
}

/// A plan totals one currency. OpenSea can return offers in WETH, USDC and
/// other currencies at once; mixing them would make the ladder and totals
/// meaningless, so keep the collection's offer currency when it has depth and
/// otherwise fall back to the currency with the most remaining units.
fn select_single_currency(
    mut offers: Vec<CollectionOffer>,
    preferred: &str,
) -> Vec<CollectionOffer> {
    if offers.is_empty() {
        return offers;
    }
    let has_preferred = offers
        .iter()
        .any(|o| o.currency.eq_ignore_ascii_case(preferred));
    if has_preferred {
        offers.retain(|o| o.currency.eq_ignore_ascii_case(preferred));
        return offers;
    }

    let mut depth: HashMap<String, u64> = HashMap::new();
    for offer in &offers {
        let slot = depth.entry(offer.currency.clone()).or_default();
        *slot = slot.saturating_add(offer.remaining_quantity);
    }
    let chosen = depth
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        .map(|(currency, _)| currency);
    if let Some(chosen) = chosen {
        offers.retain(|o| o.currency == chosen);
    }
    offers
}

pub fn plan_offer_ladder(
    mut holdings: Vec<HoldingCandidate>,
    offers: &[CollectionOffer],
    min_price_wei: U256,
) -> (Vec<PlannedInstantSale>, Vec<SkippedInstantSale>) {
    holdings.sort_by(|a, b| {
        let a_tok = parse_u256_str(&a.token_id, "tok").unwrap_or(U256::MAX);
        let b_tok = parse_u256_str(&b.token_id, "tok").unwrap_or(U256::MAX);
        a.address
            .to_ascii_lowercase()
            .cmp(&b.address.to_ascii_lowercase())
            .then_with(|| a_tok.cmp(&b_tok))
            .then_with(|| a.item_id.cmp(&b.item_id))
    });

    let had_offers_below_floor = offers.iter().any(|o| {
        parse_u256_str(&o.gross_wei, "gross")
            .map(|g| g < min_price_wei)
            .unwrap_or(false)
    });

    let mut ladder: Vec<(CollectionOffer, u64)> = offers
        .iter()
        .filter(|o| {
            o.remaining_quantity > 0
                && parse_u256_str(&o.gross_wei, "gross")
                    .map(|g| g >= min_price_wei)
                    .unwrap_or(false)
        })
        .map(|o| (o.clone(), o.remaining_quantity))
        .collect();

    let mut sales = Vec::new();
    let mut skipped = Vec::new();
    let mut cursor = 0usize;

    for h in holdings {
        while cursor < ladder.len() && ladder[cursor].1 == 0 {
            cursor += 1;
        }
        if cursor >= ladder.len() {
            skipped.push(SkippedInstantSale {
                item_id: h.item_id,
                wallet_id: h.wallet_id,
                address: h.address,
                token_id: h.token_id,
                reason: if ladder.is_empty() && had_offers_below_floor {
                    "below_floor".into()
                } else {
                    "no_offer_capacity".into()
                },
            });
            continue;
        }
        let (offer, rem) = &mut ladder[cursor];
        *rem -= 1;
        sales.push(PlannedInstantSale {
            item_id: h.item_id,
            wallet_id: h.wallet_id,
            address: h.address,
            label: h.label,
            chain_id: h.chain_id,
            chain: offer.chain.clone(),
            contract: h.contract,
            token_id: h.token_id,
            offer_hash: offer.order_hash.clone(),
            protocol_address: offer.protocol_address.clone(),
            offerer: offer.offerer.clone(),
            conduit_key: offer.conduit_key.clone(),
            fulfiller_conduit_key: String::new(),
            approved_operator: None,
            salt: offer.salt.clone(),
            currency: offer.currency.clone(),
            currency_symbol: offer.currency_symbol.clone(),
            currency_decimals: offer.currency_decimals,
            gross_wei: offer.gross_wei.clone(),
            fee_wei: offer.fee_wei.clone(),
            net_wei: offer.net_wei.clone(),
            gross_display: offer.gross_display.clone(),
            fee_display: offer.fee_display.clone(),
            net_display: offer.net_display.clone(),
            end_time: offer.end_time,
        });
    }

    (sales, skipped)
}

fn controller_from_information(data: &str) -> AppResult<String> {
    // information() returns (string, bytes32, address). The third ABI word
    // holds the controller, while the first is an offset to the version.
    if data.len() < 192 || !data.bytes().all(|b| b.is_ascii_hexdigit())
        || !data[128..152].bytes().all(|b| b == b'0')
        || data[152..192].bytes().all(|b| b == b'0')
    {
        return Err(malformed("invalid Seaport information() controller"));
    }
    Ok(format!("0x{}", data[152..192].to_ascii_lowercase()))
}

pub(crate) async fn resolve_conduit_operator_chain(
    chain_id: i64,
    fallback_rpc: &str,
    protocol_address: &str,
    conduit_key: &str,
) -> AppResult<String> {
    let protocol_clean = normalize_address(protocol_address, "protocolAddress")?;
    if !seaport::is_canonical_seaport(&protocol_clean) {
        return Err(malformed(format!(
            "unsupported Seaport protocol address: {protocol_clean}"
        )));
    }
    let key = normalize_bytes32(conduit_key, "conduitKey")?;
    if key == ZERO_BYTES32 {
        return Ok(protocol_clean);
    }
    if key != seaport::OPENSEA_CONDUIT_KEY {
        return Err(malformed("unsupported NFT approval conduit"));
    }
    let ctrl_sel = hex::encode(&keccak256(b"information()")[..4]);
    let call_ctrl = json!({
        "to": protocol_clean,
        "data": format!("0x{ctrl_sel}"),
    });
    let ctrl_resp = chain::rpc_call_chain(
        chain_id,
        fallback_rpc,
        "eth_call",
        json!([call_ctrl, "latest"]),
    )
    .await?;
    let ctrl_hex = ctrl_resp
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or("0x")
        .trim_start_matches("0x");
    let controller = controller_from_information(ctrl_hex)?;

    // getConduit(bytes32) selector = keccak256("getConduit(bytes32)")[..4]
    let get_sel = hex::encode(&keccak256(b"getConduit(bytes32)")[..4]);
    let call_conduit = json!({
        "to": controller,
        "data": format!("0x{get_sel}{}", &key[2..]),
    });
    let cond_resp = chain::rpc_call_chain(
        chain_id,
        fallback_rpc,
        "eth_call",
        json!([call_conduit, "latest"]),
    )
    .await?;
    let cond_hex = cond_resp
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or("0x")
        .trim_start_matches("0x");
    if cond_hex.len() != 128 || !cond_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(malformed(
            "ConduitController.getConduit() returned invalid data",
        ));
    }
    let conduit = format!("0x{}", cond_hex[24..64].to_ascii_lowercase());
    if conduit != seaport::OPENSEA_CONDUIT_ADDRESS
        || !cond_hex[..24].bytes().all(|b| b == b'0')
        || !cond_hex[64..127].bytes().all(|b| b == b'0')
        || !cond_hex.ends_with('1')
    {
        return Err(malformed(format!(
            "Seaport conduit {key} did not resolve to the expected OpenSea operator"
        )));
    }
    Ok(conduit)
}

async fn is_approved_for_all_chain(
    chain_id: i64,
    fallback_rpc: &str,
    contract: &str,
    owner: &str,
    operator: &str,
) -> AppResult<bool> {
    let owner_clean = normalize_address(owner, "owner")?;
    let op_clean = normalize_address(operator, "operator")?;
    let data = format!(
        "0x{IS_APPROVED_FOR_ALL_SELECTOR}{:0>64}{:0>64}",
        &owner_clean[2..],
        &op_clean[2..]
    );
    let call = json!({ "to": contract, "data": data });
    let resp = chain::rpc_call_chain(
        chain_id,
        fallback_rpc,
        "eth_call",
        json!([call, "latest"]),
    )
    .await?;
    let hex = resp
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or("0x")
        .trim_start_matches("0x");
    if hex.len() != 64 || !hex.bytes().take(63).all(|b| b == b'0') {
        return Err(malformed("isApprovedForAll returned malformed data"));
    }
    match hex.as_bytes()[63] {
        b'0' => Ok(false),
        b'1' => Ok(true),
        _ => Err(malformed("invalid isApprovedForAll boolean")),
    }
}

pub fn encode_set_approval_for_all(operator: &str, approved: bool) -> AppResult<String> {
    let op_clean = normalize_address(operator, "operator")?;
    let flag = if approved { "1" } else { "0" };
    Ok(format!(
        "0x{SET_APPROVAL_FOR_ALL_SELECTOR}{:0>64}{flag:0>64}",
        &op_clean[2..]
    ))
}

async fn fetch_collection_offers(client: &OpenSeaClient, slug: &str) -> AppResult<Vec<Value>> {
    let mut all = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..5 {
        let mut query = vec![("limit", "200")];
        if let Some(next) = &cursor {
            query.push(("next", next.as_str()));
        }
        let body = client
            .rest_get_json_query(&format!("/offers/collection/{slug}"), &query)
            .await?;
        if let Some(arr) = body.get("offers").and_then(Value::as_array) {
            all.extend(arr.iter().cloned());
        }
        cursor = body
            .get("next")
            .and_then(Value::as_str)
            .map(str::to_string)
            .filter(|s| !s.is_empty());
        if cursor.is_none() {
            break;
        }
    }
    Ok(all)
}

fn parse_collection_info(slug: &str, value: &Value) -> AppResult<CollectionListingInfo> {
    let contracts = value
        .get("contracts")
        .and_then(Value::as_array)
        .ok_or_else(|| malformed("collection contracts are missing"))?;
    let first = contracts
        .first()
        .and_then(Value::as_object)
        .ok_or_else(|| malformed("collection has no contract"))?;
    let contract = first
        .get("address")
        .and_then(Value::as_str)
        .ok_or_else(|| malformed("collection contract is missing"))?;
    let contract = normalize_address(contract, "collection contract")?;
    let chain = first
        .get("chain")
        .and_then(Value::as_str)
        .ok_or_else(|| malformed("collection chain is missing"))?
        .to_string();
    let offer_cur = value
        .get("pricing_currencies")
        .and_then(Value::as_object)
        .and_then(|m| {
            m.get("offer_currency")
                .or_else(|| m.get("listing_currency"))
        })
        .and_then(Value::as_object);
    let cur_addr = offer_cur
        .and_then(|m| m.get("address"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("0x0000000000000000000000000000000000000000");
    let cur_addr = normalize_address(cur_addr, "offer currency")?;
    let symbol = offer_cur
        .and_then(|m| m.get("symbol"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("WETH")
        .to_string();
    let decimals_u64 = offer_cur
        .and_then(|m| m.get("decimals"))
        .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
        .unwrap_or(18);
    if decimals_u64 > u64::from(MAX_CURRENCY_DECIMALS) {
        return Err(malformed("offer currency decimals out of range"));
    }
    let decimals = decimals_u64 as u32;
    let fees = value
        .get("fees")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    let obj = v.as_object()?;
                    let percent = obj
                        .get("fee")
                        .and_then(|f| f.as_f64().or_else(|| f.as_str()?.parse().ok()))?;
                    Some(crate::listing::CollectionFee {
                        percent,
                        required: obj
                            .get("required")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(CollectionListingInfo {
        slug: slug.to_string(),
        name: value
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(slug)
            .to_string(),
        chain,
        contract,
        currency: crate::listing::ListingCurrency {
            address: cur_addr,
            symbol,
            decimals,
        },
        fees,
    })
}

async fn fetch_fulfillment(client: &OpenSeaClient, sale: &PlannedInstantSale) -> AppResult<Value> {
    let req_body = json!({
        "offer": {
            "hash": sale.offer_hash,
            "chain": sale.chain,
            "protocol_address": sale.protocol_address,
        },
        "fulfiller": {
            "address": sale.address,
        },
        "consideration": {
            "asset_contract_address": sale.contract,
            "token_id": sale.token_id,
        },
        "units_to_fill": "1",
        "include_optional_creator_fees": false,
    });

    client.rest_post_json("/offers/fulfillment_data", &req_body).await
}

fn seller_key(payload: &Value) -> AppResult<String> {
    let raw = payload.pointer("/fulfillment_data/transaction/input_data/fulfillerConduitKey")
        .and_then(Value::as_str)
        .ok_or_else(|| malformed("missing fulfillerConduitKey"))?;
    let key = normalize_bytes32(raw, "fulfillerConduitKey")?;
    if key != ZERO_BYTES32 && key != seaport::OPENSEA_CONDUIT_KEY {
        return Err(malformed("unsupported seller conduit"));
    }
    Ok(key)
}

fn pin_preview(sale: &PlannedInstantSale, preview: &[PlannedInstantSale]) -> AppResult<String> {
    let prior = preview.iter().find(|p| p.item_id == sale.item_id)
        .ok_or_else(|| malformed("sale was not previewed; refresh offers"))?;
    if prior.chain_id != sale.chain_id || prior.wallet_id != sale.wallet_id
        || prior.contract != sale.contract || prior.token_id != sale.token_id
        || prior.protocol_address != sale.protocol_address
        || prior.currency != sale.currency || prior.currency_decimals != sale.currency_decimals
        || parse_u256_str(&sale.net_wei, "net")? < parse_u256_str(&prior.net_wei, "preview net")?
    {
        return Err(malformed("sale terms changed; refresh offers"));
    }
    Ok(prior.fulfiller_conduit_key.clone())
}

pub async fn prepare(
    item_ids: Vec<i64>,
    min_price: Option<String>,
    preview: Option<&[PlannedInstantSale]>,
) -> AppResult<InstantSellPlan> {
    if !crate::vault::is_unlocked()? {
        return Err(AppError::VaultLocked);
    }
    let mut ids = item_ids;
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Err(malformed("select at least one NFT"));
    }
    let cached = transfer::load_cached_nfts(&ids)?;
    let items: Vec<&transfer::CachedNft> = ids
        .iter()
        .map(|id| {
            cached
                .get(id)
                .ok_or_else(|| AppError::NotFound(format!("cached NFT #{id}")))
        })
        .collect::<AppResult<Vec<_>>>()?;

    let mut collections = HashSet::new();
    for item in &items {
        collections.insert((item.chain_id, item.contract.to_ascii_lowercase()));
    }
    if collections.len() != 1 {
        return Err(malformed("select NFTs from one collection at a time"));
    }
    let (chain_id, contract) = collections.into_iter().next().unwrap();

    let client = OpenSeaClient::new()?;
    let resolved = client
        .resolve_collection(&contract, Some(chain_id as u64))
        .await?
        .ok_or_else(|| malformed("collection not found on OpenSea"))?;
    let col_json = client
        .rest_get_json(&format!("/collections/{}", resolved.slug))
        .await?;
    let mut collection = parse_collection_info(&resolved.slug, &col_json)?;
    collection.contract = contract.clone();
    if !resolved.chain_identifier.is_empty() {
        collection.chain = resolved.chain_identifier.clone();
    }

    let raw_offers = fetch_collection_offers(&client, &resolved.slug).await?;
    let now_sec = chrono::Utc::now().timestamp();
    let mut offers = assemble_offer_book(&raw_offers, &resolved.slug, &collection.chain, &contract, now_sec);
    if let Some(previous) = preview {
        let expected = previous.first().ok_or_else(|| malformed("preview the sale first"))?;
        offers.retain(|o| o.currency == expected.currency && o.currency_decimals == expected.currency_decimals);
        if offers.is_empty() {
            return Err(malformed("previewed offer currency unavailable; refresh offers"));
        }
    } else {
        offers = select_single_currency(offers, &collection.currency.address);
    }
    if let Some(first) = offers.first() {
        if offers.iter().any(|o| o.currency_decimals != first.currency_decimals) {
            return Err(malformed("inconsistent offer currency decimals"));
        }
        collection.currency.address = first.currency.clone();
        collection.currency.symbol = first.currency_symbol.clone();
        collection.currency.decimals = first.currency_decimals;
    }

    let min_price_wei = match min_price
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(s) => parse_decimal_units(s, collection.currency.decimals)?,
        None => U256::ZERO,
    };

    let mut holdings = Vec::with_capacity(ids.len());
    for id in &ids {
        let nft = cached.get(id).unwrap();
        let wallet = wallet_store::get_wallet(nft.wallet_id)?;
        holdings.push(HoldingCandidate {
            item_id: *id,
            wallet_id: nft.wallet_id,
            address: normalize_address(&wallet.address, "wallet")?,
            label: wallet.label,
            chain_id,
            contract: contract.clone(),
            token_id: nft.token_id.clone(),
        });
    }

    let (mut sales, skipped) = plan_offer_ladder(holdings, &offers, min_price_wei);

    // Check conduit operator approvals per (wallet, conduit_key, protocol_address)
    let chains = chain::list_chains()?;
    let chain_row = chains
        .into_iter()
        .find(|c| c.chain_id == chain_id)
        .ok_or_else(|| AppError::NotFound(format!("chain {chain_id}")))?;

    let mut operator_cache: HashMap<(String, String), String> = HashMap::new();
    // Approval is per (wallet, NFT contract, operator): one conduit can serve
    // several collections, and setApprovalForAll on one contract says nothing
    // about another.
    let mut checked_wallets: HashMap<(i64, String, String), bool> = HashMap::new();
    let mut approvals = Vec::new();

    for sale in &mut sales {
        // The buyer's order conduit only moves their payment. Discover the
        // seller route at preview and pin it for approval and execution.
        sale.fulfiller_conduit_key = match preview {
            Some(previous) => pin_preview(sale, previous)?,
            None => seller_key(&fetch_fulfillment(&client, sale).await?)?,
        };
        let op_key = (sale.protocol_address.clone(), sale.fulfiller_conduit_key.clone());
        let operator = if let Some(op) = operator_cache.get(&op_key) {
            op.clone()
        } else {
            let op = resolve_conduit_operator_chain(
                chain_id,
                &chain_row.rpc_url,
                &sale.protocol_address,
                &sale.fulfiller_conduit_key,
            )
            .await?;
            operator_cache.insert(op_key, op.clone());
            op
        };
        let approval_key = (sale.wallet_id, sale.contract.clone(), operator.clone());
        if let Some(&approved) = checked_wallets.get(&approval_key) {
            sale.approved_operator = approved.then_some(operator);
            continue;
        }
        let approved = is_approved_for_all_chain(
            chain_id,
            &chain_row.rpc_url,
            &sale.contract,
            &sale.address,
            &operator,
        )
        .await?;
        checked_wallets.insert(approval_key, approved);
        if approved {
            sale.approved_operator = Some(operator);
        } else {
            approvals.push(PlannedApproval {
                wallet_id: sale.wallet_id,
                address: sale.address.clone(),
                label: sale.label.clone(),
                chain_id,
                from: sale.address.clone(),
                to: sale.contract.clone(),
                data: encode_set_approval_for_all(&operator, true)?,
                value: "0".into(),
                contract: sale.contract.clone(),
                token_id: sale.token_id.clone(),
            });
        }
    }

    let mut total_gross = U256::ZERO;
    let mut total_fee = U256::ZERO;
    let mut total_net = U256::ZERO;
    for sale in &sales {
        total_gross += parse_u256_str(&sale.gross_wei, "gross")?;
        total_fee += parse_u256_str(&sale.fee_wei, "fee")?;
        total_net += parse_u256_str(&sale.net_wei, "net")?;
    }
    let dec = collection.currency.decimals;
    let sym = &collection.currency.symbol;

    Ok(InstantSellPlan {
        min_price_wei: min_price_wei.to_string(),
        min_price_display: format!("{} {sym}", format_units(min_price_wei, dec)),
        total_gross_wei: total_gross.to_string(),
        total_fee_wei: total_fee.to_string(),
        total_net_wei: total_net.to_string(),
        total_gross_display: format!("{} {sym}", format_units(total_gross, dec)),
        total_fee_display: format!("{} {sym}", format_units(total_fee, dec)),
        total_net_display: format!("{} {sym}", format_units(total_net, dec)),
        collection,
        offers,
        sales,
        skipped,
        approvals,
    })
}

pub async fn enqueue_approvals(
    item_ids: Vec<i64>,
    min_price: Option<String>,
    preview: &[PlannedInstantSale],
) -> AppResult<Vec<MintTaskRow>> {
    let plan = prepare(item_ids, min_price, Some(preview)).await?;
    let mut out = Vec::new();
    for approval in &plan.approvals {
        let args = EnqueueArgs {
            wallet_id: approval.wallet_id,
            chain_id: approval.chain_id,
            contract: approval.to.clone(),
            quantity: 1,
            value_wei: Some("0".into()),
            is_hex: true,
            calldata: Some(approval.data.clone()),
            mode: Some("execute".into()),
            ..Default::default()
        };
        out.push(mint::enqueue_inner(args, "pending", "approval")?);
    }
    if !out.is_empty() {
        wallet_store::log_activity(
            "instant_sell.approve",
            &format!("Queued {} instant-sell collection approval(s)", out.len()),
            None,
            true,
        );
    }
    Ok(out)
}

#[derive(Clone, Debug)]
pub struct CriteriaResolver {
    pub order_index: U256,
    pub side: u8,
    pub index: U256,
    pub identifier: U256,
    pub criteria_proof: Vec<B256>,
}

fn word_u256(v: U256) -> [u8; 32] {
    v.to_be_bytes()
}

fn word_usize(v: usize) -> [u8; 32] {
    U256::from(v).to_be_bytes()
}

fn word_u8(v: u8) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[31] = v;
    out
}

fn word_address(s: &str, label: &str) -> AppResult<[u8; 32]> {
    let addr: Address = s
        .parse()
        .map_err(|_| malformed(format!("{label} is not a valid address")))?;
    let mut out = [0u8; 32];
    out[12..].copy_from_slice(addr.as_slice());
    Ok(out)
}

fn word_b256(s: &str, label: &str) -> AppResult<[u8; 32]> {
    let b: B256 = s
        .parse()
        .map_err(|_| malformed(format!("{label} is not valid bytes32")))?;
    let mut out = [0u8; 32];
    out.copy_from_slice(b.as_slice());
    Ok(out)
}

fn encode_bytes_tail(hex_str: &str, label: &str) -> AppResult<Vec<u8>> {
    let s = hex_str.trim();
    let raw = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .ok_or_else(|| malformed(format!("{label} must be 0x-prefixed hex")))?;
    let bytes = hex::decode(raw).map_err(|_| malformed(format!("{label} is not valid hex")))?;
    let mut out = Vec::with_capacity(32 + bytes.len().div_ceil(32) * 32);
    out.extend_from_slice(&word_usize(bytes.len()));
    out.extend_from_slice(&bytes);
    let rem = bytes.len() % 32;
    if rem != 0 {
        out.extend(std::iter::repeat_n(0u8, 32 - rem));
    }
    Ok(out)
}

fn encode_offer_array(items: &[OfferItem]) -> AppResult<Vec<u8>> {
    let mut out = Vec::with_capacity(32 + items.len() * 5 * 32);
    out.extend_from_slice(&word_usize(items.len()));
    for item in items {
        out.extend_from_slice(&word_u8(item.item_type));
        out.extend_from_slice(&word_address(&item.token, "offer.token")?);
        out.extend_from_slice(&word_u256(parse_u256_str(
            &item.identifier_or_criteria,
            "offer.identifierOrCriteria",
        )?));
        out.extend_from_slice(&word_u256(parse_u256_str(
            &item.start_amount,
            "offer.startAmount",
        )?));
        out.extend_from_slice(&word_u256(parse_u256_str(
            &item.end_amount,
            "offer.endAmount",
        )?));
    }
    Ok(out)
}

fn encode_consideration_array(items: &[ConsiderationItem]) -> AppResult<Vec<u8>> {
    let mut out = Vec::with_capacity(32 + items.len() * 6 * 32);
    out.extend_from_slice(&word_usize(items.len()));
    for item in items {
        out.extend_from_slice(&word_u8(item.item_type));
        out.extend_from_slice(&word_address(&item.token, "consideration.token")?);
        out.extend_from_slice(&word_u256(parse_u256_str(
            &item.identifier_or_criteria,
            "consideration.identifierOrCriteria",
        )?));
        out.extend_from_slice(&word_u256(parse_u256_str(
            &item.start_amount,
            "consideration.startAmount",
        )?));
        out.extend_from_slice(&word_u256(parse_u256_str(
            &item.end_amount,
            "consideration.endAmount",
        )?));
        out.extend_from_slice(&word_address(&item.recipient, "consideration.recipient")?);
    }
    Ok(out)
}

fn encode_order_parameters(
    params: &OrderComponents,
    total_original_consideration_items: U256,
) -> AppResult<Vec<u8>> {
    let offer_enc = encode_offer_array(&params.offer)?;
    let cons_enc = encode_consideration_array(&params.consideration)?;
    let head_len = 11 * 32;
    let mut out = Vec::with_capacity(head_len + offer_enc.len() + cons_enc.len());
    out.extend_from_slice(&word_address(&params.offerer, "offerer")?);
    out.extend_from_slice(&word_address(&params.zone, "zone")?);
    out.extend_from_slice(&word_usize(head_len));
    out.extend_from_slice(&word_usize(head_len + offer_enc.len()));
    out.extend_from_slice(&word_u8(params.order_type));
    out.extend_from_slice(&word_u256(parse_u256_str(&params.start_time, "startTime")?));
    out.extend_from_slice(&word_u256(parse_u256_str(&params.end_time, "endTime")?));
    out.extend_from_slice(&word_b256(&params.zone_hash, "zoneHash")?);
    out.extend_from_slice(&word_u256(parse_u256_str(&params.salt, "salt")?));
    out.extend_from_slice(&word_b256(&params.conduit_key, "conduitKey")?);
    out.extend_from_slice(&word_u256(total_original_consideration_items));
    out.extend_from_slice(&offer_enc);
    out.extend_from_slice(&cons_enc);
    Ok(out)
}

fn encode_advanced_order(
    params: &OrderComponents,
    total_original_consideration_items: U256,
    numerator: U256,
    denominator: U256,
    signature: &str,
    extra_data: &str,
) -> AppResult<Vec<u8>> {
    let params_enc = encode_order_parameters(params, total_original_consideration_items)?;
    let sig_enc = encode_bytes_tail(signature, "signature")?;
    let extra_enc = encode_bytes_tail(extra_data, "extraData")?;
    let head_len = 5 * 32;
    let mut out = Vec::with_capacity(head_len + params_enc.len() + sig_enc.len() + extra_enc.len());
    out.extend_from_slice(&word_usize(head_len));
    out.extend_from_slice(&word_u256(numerator));
    out.extend_from_slice(&word_u256(denominator));
    out.extend_from_slice(&word_usize(head_len + params_enc.len()));
    out.extend_from_slice(&word_usize(head_len + params_enc.len() + sig_enc.len()));
    out.extend_from_slice(&params_enc);
    out.extend_from_slice(&sig_enc);
    out.extend_from_slice(&extra_enc);
    Ok(out)
}

fn encode_criteria_resolvers(resolvers: &[CriteriaResolver]) -> Vec<u8> {
    let mut encoded_items: Vec<Vec<u8>> = Vec::with_capacity(resolvers.len());
    for r in resolvers {
        let head_len = 5 * 32;
        let mut item = Vec::with_capacity(head_len + 32 + r.criteria_proof.len() * 32);
        item.extend_from_slice(&word_u256(r.order_index));
        item.extend_from_slice(&word_u8(r.side));
        item.extend_from_slice(&word_u256(r.index));
        item.extend_from_slice(&word_u256(r.identifier));
        item.extend_from_slice(&word_usize(head_len));
        item.extend_from_slice(&word_usize(r.criteria_proof.len()));
        for p in &r.criteria_proof {
            let mut w = [0u8; 32];
            w.copy_from_slice(p.as_slice());
            item.extend_from_slice(&w);
        }
        encoded_items.push(item);
    }
    let offsets_len = resolvers.len() * 32;
    let mut out =
        Vec::with_capacity(32 + offsets_len + encoded_items.iter().map(Vec::len).sum::<usize>());
    out.extend_from_slice(&word_usize(resolvers.len()));
    let mut running = offsets_len;
    for item in &encoded_items {
        out.extend_from_slice(&word_usize(running));
        running += item.len();
    }
    for item in encoded_items {
        out.extend_from_slice(&item);
    }
    out
}

pub struct FulfillAdvancedOrderArgs<'a> {
    pub params: &'a OrderComponents,
    pub total_original_consideration_items: U256,
    pub numerator: U256,
    pub denominator: U256,
    pub signature: &'a str,
    pub extra_data: &'a str,
    pub resolvers: &'a [CriteriaResolver],
    pub fulfiller_conduit_key: &'a str,
    pub recipient: &'a str,
}

pub fn encode_fulfill_advanced_order(args: &FulfillAdvancedOrderArgs<'_>) -> AppResult<String> {
    let adv_enc = encode_advanced_order(
        args.params,
        args.total_original_consideration_items,
        args.numerator,
        args.denominator,
        args.signature,
        args.extra_data,
    )?;
    let res_enc = encode_criteria_resolvers(args.resolvers);
    let head_len = 4 * 32;
    let selector = &keccak256(FULFILL_ADVANCED_ORDER_SIG.as_bytes())[..4];
    let mut out = Vec::with_capacity(4 + head_len + adv_enc.len() + res_enc.len());
    out.extend_from_slice(selector);
    out.extend_from_slice(&word_usize(head_len));
    out.extend_from_slice(&word_usize(head_len + adv_enc.len()));
    out.extend_from_slice(&word_b256(
        args.fulfiller_conduit_key,
        "fulfillerConduitKey",
    )?);
    out.extend_from_slice(&word_address(args.recipient, "recipient")?);
    out.extend_from_slice(&adv_enc);
    out.extend_from_slice(&res_enc);
    Ok(format!("0x{}", hex::encode(out)))
}

/// Validate OpenSea `/offers/fulfillment_data` response against the planned sale
/// and return the encoded `fulfillAdvancedOrder` calldata.
pub fn build_fulfillment_calldata(
    payload: &Value,
    sale: &PlannedInstantSale,
    now_sec: i64,
) -> AppResult<String> {
    let tx = payload
        .get("fulfillment_data")
        .and_then(|f| f.get("transaction"))
        .and_then(Value::as_object)
        .ok_or_else(|| malformed("fulfillment_data.transaction is missing"))?;

    let function = tx
        .get("function")
        .and_then(Value::as_str)
        .ok_or_else(|| malformed("fulfillment function is missing"))?;
    if !function.starts_with("fulfillAdvancedOrder(") {
        return Err(malformed(format!(
            "unsupported fulfillment function: {function}"
        )));
    }
    let tx_chain = tx
        .get("chain")
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
        .ok_or_else(|| malformed("fulfillment transaction.chain is invalid"))?;
    if tx_chain != sale.chain_id {
        return Err(malformed(format!(
            "fulfillment chain mismatch: expected {}, got {tx_chain}",
            sale.chain_id
        )));
    }
    let to = normalize_address(
        tx.get("to")
            .and_then(Value::as_str)
            .ok_or_else(|| malformed("fulfillment transaction.to is missing"))?,
        "transaction.to",
    )?;
    if to != sale.protocol_address || !seaport::is_canonical_seaport(&to) {
        return Err(malformed(format!(
            "fulfillment target mismatch or non-canonical Seaport: expected {}, got {to}",
            sale.protocol_address
        )));
    }
    let val = tx
        .get("value")
        .map(|v| parse_u256_val(v, "transaction.value"))
        .transpose()?
        .unwrap_or(U256::ZERO);
    if !val.is_zero() {
        return Err(malformed(
            "offer fulfillment must not send native value from seller",
        ));
    }

    let input = tx
        .get("input_data")
        .and_then(Value::as_object)
        .ok_or_else(|| malformed("fulfillment input_data is missing"))?;
    let adv = input
        .get("advancedOrder")
        .and_then(Value::as_object)
        .ok_or_else(|| malformed("advancedOrder is missing"))?;
    let params_val = adv
        .get("parameters")
        .ok_or_else(|| malformed("advancedOrder.parameters is missing"))?;

    let mut params_with_counter = params_val.clone();
    if let Some(p_obj) = params_with_counter.as_object_mut() {
        if !p_obj.contains_key("counter") {
            p_obj.insert("counter".into(), json!("0"));
        }
    }
    let params = seaport::parse_order_components(&params_with_counter)?;
    let total_orig = params_val
        .get("totalOriginalConsiderationItems")
        .map(|v| parse_u256_val(v, "totalOriginalConsiderationItems"))
        .transpose()?
        .unwrap_or_else(|| U256::from(params.consideration.len()));

    if normalize_address(&params.offerer, "offerer")? != sale.offerer {
        return Err(malformed("fulfillment offerer does not match offer"));
    }
    if parse_u256_str(&params.salt, "salt")? != parse_u256_str(&sale.salt, "expected salt")? {
        return Err(malformed("fulfillment salt does not match offer"));
    }
    let start_u256 = parse_u256_str(&params.start_time, "startTime")?;
    let start_sec = i64::try_from(u64::try_from(start_u256).unwrap_or(i64::MAX as u64))
        .unwrap_or(i64::MAX);
    if start_sec > now_sec {
        return Err(malformed("offer has not started yet"));
    }
    let end_u256 = parse_u256_str(&params.end_time, "endTime")?;
    let end_sec = i64::try_from(u64::try_from(end_u256).unwrap_or(0)).unwrap_or(0);
    if end_sec != sale.end_time || end_sec <= now_sec {
        return Err(malformed("offer has expired or endTime changed"));
    }
    if normalize_bytes32(&params.conduit_key, "conduitKey")? != sale.conduit_key {
        return Err(malformed("fulfillment conduitKey does not match offer"));
    }

    let econ = offer_economics(&params)
        .ok_or_else(|| malformed("fulfillment order economics are invalid"))?;
    if econ.currency != sale.currency || econ.nft_contract != sale.contract {
        return Err(malformed("fulfillment asset/currency mismatch"));
    }
    let expected_gross = parse_u256_str(&sale.gross_wei, "expected gross")?;
    let expected_net = parse_u256_str(&sale.net_wei, "expected net")?;
    if econ.gross_wei < expected_gross || econ.net_wei < expected_net {
        return Err(malformed("fulfillment payout is below the planned offer"));
    }

    let nft_indices: Vec<usize> = params
        .consideration
        .iter()
        .enumerate()
        .filter(|(_, item)| item.item_type >= 2 && item.item_type <= 5)
        .map(|(idx, _)| idx)
        .collect();
    if nft_indices.len() != 1 {
        return Err(malformed("expected exactly one NFT consideration item"));
    }
    let nft_index = nft_indices[0];
    let nft_item = &params.consideration[nft_index];
    if nft_item.item_type != 4 && nft_item.item_type != 5 {
        return Err(malformed(
            "expected criteria-based NFT consideration item (type 4 or 5)",
        ));
    }
    if parse_u256_str(&nft_item.identifier_or_criteria, "nft identifier")? != U256::ZERO {
        return Err(malformed("offer is not a collection-wide bid"));
    }
    if normalize_address(&nft_item.recipient, "nft recipient")? != sale.offerer {
        return Err(malformed("NFT consideration recipient is not the offerer"));
    }

    let numerator = parse_u256_val(
        adv.get("numerator").unwrap_or(&Value::Null),
        "advancedOrder.numerator",
    )?;
    let denominator = parse_u256_val(
        adv.get("denominator").unwrap_or(&Value::Null),
        "advancedOrder.denominator",
    )?;
    let nft_units = parse_u256_str(&nft_item.start_amount, "nft units")?;
    if numerator.is_zero()
        || denominator.is_zero()
        || nft_units.checked_mul(numerator) != Some(denominator)
    {
        return Err(malformed("fulfillment fraction must fill exactly 1 unit"));
    }

    let signature = adv
        .get("signature")
        .and_then(Value::as_str)
        .ok_or_else(|| malformed("advancedOrder.signature is missing"))?;
    let extra_data = adv.get("extraData").and_then(Value::as_str).unwrap_or("0x");

    let resolvers_arr = input
        .get("criteriaResolvers")
        .and_then(Value::as_array)
        .ok_or_else(|| malformed("criteriaResolvers is missing"))?;
    if resolvers_arr.len() != 1 {
        return Err(malformed("expected exactly one criteria resolver"));
    }
    let res_obj = resolvers_arr[0]
        .as_object()
        .ok_or_else(|| malformed("criteriaResolver is not an object"))?;
    let order_index = parse_u256_val(
        res_obj.get("orderIndex").unwrap_or(&Value::Null),
        "criteriaResolver.orderIndex",
    )?;
    let side_u256 = parse_u256_val(
        res_obj.get("side").unwrap_or(&Value::Null),
        "criteriaResolver.side",
    )?;
    let index = parse_u256_val(
        res_obj.get("index").unwrap_or(&Value::Null),
        "criteriaResolver.index",
    )?;
    let identifier = parse_u256_val(
        res_obj.get("identifier").unwrap_or(&Value::Null),
        "criteriaResolver.identifier",
    )?;
    let expected_token = parse_u256_str(&sale.token_id, "sale.token_id")?;
    if !order_index.is_zero()
        || side_u256 != U256::from(1u64)
        || index != U256::from(nft_index)
        || identifier != expected_token
    {
        return Err(malformed(
            "criteriaResolver does not match the planned NFT token",
        ));
    }
    let proof_arr: &[Value] = match res_obj.get("criteriaProof") {
        None | Some(Value::Null) => &[],
        Some(Value::Array(items)) => items,
        Some(_) => return Err(malformed("criteriaProof is not an array")),
    };
    let mut criteria_proof = Vec::with_capacity(proof_arr.len());
    for p in proof_arr {
        let s = p
            .as_str()
            .ok_or_else(|| malformed("criteriaProof element is not a string"))?;
        let b: B256 = s
            .parse()
            .map_err(|_| malformed("criteriaProof element is not bytes32"))?;
        criteria_proof.push(b);
    }

    let fulfiller_conduit_key = seller_key(payload)?;
    let operator = if fulfiller_conduit_key == ZERO_BYTES32 {
        sale.protocol_address.as_str()
    } else {
        seaport::OPENSEA_CONDUIT_ADDRESS
    };
    if sale.fulfiller_conduit_key != fulfiller_conduit_key
        || sale.approved_operator.as_deref() != Some(operator)
    {
        return Err(malformed("seller operator changed or not approved; refresh offers"));
    }
    let recipient = normalize_address(
        input
            .get("recipient")
            .and_then(Value::as_str)
            .unwrap_or(&sale.address),
        "recipient",
    )?;
    if recipient != "0x0000000000000000000000000000000000000000" && recipient != sale.address {
        return Err(malformed(
            "fulfillment recipient is neither the seller wallet nor zero address",
        ));
    }

    let resolvers = [CriteriaResolver {
        order_index,
        side: 1,
        index,
        identifier,
        criteria_proof,
    }];
    let mut calldata = encode_fulfill_advanced_order(&FulfillAdvancedOrderArgs {
        params: &params,
        total_original_consideration_items: total_orig,
        numerator,
        denominator,
        signature,
        extra_data,
        resolvers: &resolvers,
        fulfiller_conduit_key: &fulfiller_conduit_key,
        recipient: &recipient,
    })?;

    if let Some(suffix) = tx
        .get("calldata_suffix")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let clean = suffix
            .strip_prefix("0x")
            .or_else(|| suffix.strip_prefix("0X"))
            .unwrap_or(suffix);
        if !clean.is_empty() {
            if !clean.len().is_multiple_of(2) || !clean.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(malformed("calldata_suffix is not valid hex"));
            }
            calldata.push_str(&clean.to_ascii_lowercase());
        }
    }

    Ok(calldata)
}

#[derive(Clone, Debug, Serialize)]
pub struct InstantSellItemResult {
    pub item_id: i64,
    pub wallet_id: i64,
    pub address: String,
    pub token_id: String,
    pub offer_hash: String,
    pub net_display: String,
    pub ok: bool,
    pub task_id: Option<i64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct InstantSellSubmitResult {
    pub queued: usize,
    pub failed: usize,
    pub results: Vec<InstantSellItemResult>,
    pub tasks: Vec<MintTaskRow>,
}

pub async fn submit(
    item_ids: Vec<i64>,
    min_price: Option<String>,
    rpc_endpoints: Option<Vec<String>>,
    preview: &[PlannedInstantSale],
) -> AppResult<InstantSellSubmitResult> {
    let plan = prepare(item_ids, min_price, Some(preview)).await?;
    if !plan.approvals.is_empty() {
        return Err(malformed(
            "approve the collection operator first before executing instant sell",
        ));
    }
    if plan.sales.is_empty() {
        return Err(malformed("no holdings matched an active collection offer"));
    }

    let client = OpenSeaClient::new()?;
    let mut results = Vec::with_capacity(plan.sales.len());
    let mut tasks = Vec::new();
    let mut queued = 0usize;
    let mut failed = 0usize;

    for sale in &plan.sales {
        let outcome: AppResult<MintTaskRow> = async {
            let resp = fetch_fulfillment(&client, sale).await?;
            let calldata = build_fulfillment_calldata(&resp, sale, chrono::Utc::now().timestamp())?;
            let args = EnqueueArgs {
                wallet_id: sale.wallet_id,
                chain_id: sale.chain_id,
                contract: sale.protocol_address.clone(),
                quantity: 1,
                value_wei: Some("0".into()),
                is_hex: true,
                calldata: Some(calldata),
                mode: Some("execute".into()),
                rpc_endpoints: rpc_endpoints.clone(),
                ..Default::default()
            };
            mint::enqueue_inner(args, "pending", "instant_sell")
        }
        .await;

        match outcome {
            Ok(task) => {
                queued += 1;
                results.push(InstantSellItemResult {
                    item_id: sale.item_id,
                    wallet_id: sale.wallet_id,
                    address: sale.address.clone(),
                    token_id: sale.token_id.clone(),
                    offer_hash: sale.offer_hash.clone(),
                    net_display: format!("{} {}", sale.net_display, sale.currency_symbol),
                    ok: true,
                    task_id: Some(task.id),
                    error: None,
                });
                tasks.push(task);
            }
            Err(e) => {
                failed += 1;
                results.push(InstantSellItemResult {
                    item_id: sale.item_id,
                    wallet_id: sale.wallet_id,
                    address: sale.address.clone(),
                    token_id: sale.token_id.clone(),
                    offer_hash: sale.offer_hash.clone(),
                    net_display: format!("{} {}", sale.net_display, sale.currency_symbol),
                    ok: false,
                    task_id: None,
                    error: Some(e.to_string()),
                });
            }
        }
    }

    wallet_store::log_activity(
        "instant_sell.submit",
        &format!(
            "Instant sell {}: {queued} queued, {failed} failed",
            plan.collection.slug
        ),
        None,
        failed == 0,
    );

    Ok(InstantSellSubmitResult {
        queued,
        failed,
        results,
        tasks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const WETH: &str = "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2";
    const NFT: &str = "0x1111111111111111111111111111111111111111";
    const BUYER: &str = "0x2222222222222222222222222222222222222222";
    const FEE_RECIPIENT: &str = "0x3333333333333333333333333333333333333333";
    const SELLER: &str = "0x4444444444444444444444444444444444444444";

    #[test]
    fn reads_controller_from_third_information_word() {
        let address = "12".repeat(20);
        let data = format!("{:064x}{:064x}{address:0>64}", 96, 45);
        assert_eq!(controller_from_information(&data).unwrap(), format!("0x{address}"));
        assert!(controller_from_information(&data[..128]).is_err());
        assert!(controller_from_information(&"0".repeat(192)).is_err());
    }

    #[tokio::test]
    async fn rejects_unknown_conduit_before_rpc() {
        let key = format!("0x{}", "11".repeat(32));
        let err = resolve_conduit_operator_chain(1, "", seaport::SEAPORT_V16_ADDRESS, &key)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("unsupported NFT approval conduit"));
    }

    fn sample_offer_json(hash_byte: &str, gross: &str, fee: &str, qty: u64) -> Value {
        let hash = format!("0x{}", hash_byte.repeat(64));
        json!({
            "order_hash": hash,
            "chain": "ethereum",
            "protocol_address": SEAPORT_V16_ADDRESS,
            "status": "ACTIVE",
            "remaining_quantity": qty,
            "criteria": {
                "collection": { "slug": "test-nft" },
                "trait": null,
                "traits": [],
                "numeric_traits": [],
                "encoded_token_ids": null
            },
            "price": {
                "currency": "WETH",
                "decimals": 18,
                "value": gross
            },
            "protocol_data": {
                "parameters": {
                    "offerer": BUYER,
                    "zone": "0x0000000000000000000000000000000000000000",
                    "offer": [{
                        "itemType": 1,
                        "token": WETH,
                        "identifierOrCriteria": "0",
                        "startAmount": gross,
                        "endAmount": gross
                    }],
                    "consideration": [
                        {
                            "itemType": 4,
                            "token": NFT,
                            "identifierOrCriteria": "0",
                            "startAmount": qty.to_string(),
                            "endAmount": qty.to_string(),
                            "recipient": BUYER
                        },
                        {
                            "itemType": 1,
                            "token": WETH,
                            "identifierOrCriteria": "0",
                            "startAmount": fee,
                            "endAmount": fee,
                            "recipient": FEE_RECIPIENT
                        }
                    ],
                    "orderType": 2,
                    "startTime": "100",
                    "endTime": "2000000000",
                    "zoneHash": ZERO_BYTES32,
                    "salt": "99",
                    "conduitKey": ZERO_BYTES32,
                    "counter": "0"
                }
            }
        })
    }

    #[test]
    fn computes_offer_economics_and_sorts_ladder() {
        let o1 = sample_offer_json("a", "1000000000000000000", "50000000000000000", 1);
        let o2 = sample_offer_json("b", "2400000000000000000", "100000000000000000", 2);
        let book = assemble_offer_book(&[o1, o2], "test-nft", "ethereum", NFT, 1000);
        assert_eq!(book.len(), 2);
        // o2 per-unit net is 1.15 WETH > o1 per-unit net 0.95 WETH
        assert_eq!(book[0].net_display, "1.15");
        assert_eq!(book[0].remaining_quantity, 2);
        assert_eq!(book[1].net_display, "0.95");

        let holdings = vec![
            HoldingCandidate {
                item_id: 1,
                wallet_id: 10,
                address: SELLER.into(),
                label: "W1".into(),
                chain_id: 1,
                contract: NFT.into(),
                token_id: "1".into(),
            },
            HoldingCandidate {
                item_id: 2,
                wallet_id: 10,
                address: SELLER.into(),
                label: "W1".into(),
                chain_id: 1,
                contract: NFT.into(),
                token_id: "2".into(),
            },
            HoldingCandidate {
                item_id: 3,
                wallet_id: 10,
                address: SELLER.into(),
                label: "W1".into(),
                chain_id: 1,
                contract: NFT.into(),
                token_id: "3".into(),
            },
            HoldingCandidate {
                item_id: 4,
                wallet_id: 10,
                address: SELLER.into(),
                label: "W1".into(),
                chain_id: 1,
                contract: NFT.into(),
                token_id: "4".into(),
            },
        ];
        let (sales, skipped) = plan_offer_ladder(holdings, &book, U256::ZERO);
        assert_eq!(sales.len(), 3);
        assert_eq!(sales[0].net_display, "1.15");
        assert_eq!(sales[1].net_display, "1.15");
        assert_eq!(sales[2].net_display, "0.95");
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].reason, "no_offer_capacity");
    }

    #[test]
    fn offer_book_uses_one_currency() {
        const USDC: &str = "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48";
        let weth = sample_offer_json("a", "1000000000000000000", "50000000000000000", 1);
        let mut usdc = sample_offer_json("b", "2000000", "100000", 5);
        usdc["price_per_item"] = json!({
            "currency": "USDC",
            "decimals": 6,
            "value": "400000"
        });
        usdc["protocol_data"]["parameters"]["offer"][0]["token"] = json!(USDC);
        usdc["protocol_data"]["parameters"]["consideration"][1]["token"] = json!(USDC);

        let mixed = assemble_offer_book(&[weth, usdc], "test-nft", "ethereum", NFT, 1000);
        assert_eq!(mixed.len(), 2);

        let preferred = select_single_currency(mixed.clone(), WETH);
        assert_eq!(preferred.len(), 1);
        assert_eq!(preferred[0].currency, WETH);

        let fallback = select_single_currency(mixed, "0x0000000000000000000000000000000000000000");
        assert_eq!(fallback.len(), 1);
        assert_eq!(fallback[0].currency, USDC);
        assert_eq!(fallback[0].remaining_quantity, 5);
    }

    #[test]
    fn parses_live_shaped_bayc_offer() {
        const BAYC: &str = "0xbc4ca0eda7647a8ab7c2061c2e118a18a936f13d";
        let raw = json!({
            "order_hash": "0x67908275fbae2a821d2c56cc9d0d2c0924ff93a4619d322de23b6dbcd3bd31c6",
            "chain": "ethereum",
            "protocol_address": SEAPORT_V16_ADDRESS,
            "status": "ACTIVE",
            "remaining_quantity": 1,
            "criteria": {
                "collection": { "slug": "boredapeyachtclub" },
                "contract": { "address": BAYC },
                "traits": null,
                "numeric_traits": null,
                "encoded_token_ids": "*"
            },
            "price": {
                "currency": "WETH",
                "decimals": 18,
                "value": "5920000000000000000"
            },
            "price_per_item": {
                "currency": "WETH",
                "decimals": 18,
                "value": "5920000000000000000"
            },
            "protocol_data": {
                "parameters": {
                    "offerer": "0x2f351f3834ac78e9745753b32088d5b28091c8f2",
                    "zone": "0x0000000000000000000000000000000000000000",
                    "offer": [{
                        "itemType": 1,
                        "token": WETH,
                        "identifierOrCriteria": "0",
                        "startAmount": "5920000000000000000",
                        "endAmount": "5920000000000000000"
                    }],
                    "consideration": [
                        {
                            "itemType": 4,
                            "token": BAYC,
                            "identifierOrCriteria": "0",
                            "startAmount": "1",
                            "endAmount": "1",
                            "recipient": "0x2f351f3834ac78e9745753b32088d5b28091c8f2"
                        },
                        {
                            "itemType": 1,
                            "token": WETH,
                            "identifierOrCriteria": "0",
                            "startAmount": "59200000000000000",
                            "endAmount": "59200000000000000",
                            "recipient": "0x0000a26b00c1f0df003000390027140000faa719"
                        }
                    ],
                    "orderType": 2,
                    "startTime": "100",
                    "endTime": "2000000000",
                    "zoneHash": ZERO_BYTES32,
                    "salt": "123",
                    "conduitKey": "0x0000007b02230091a7ed01230072f7006a004d60a8d4e71d599b8104250f0000",
                    "counter": "0"
                }
            }
        });

        let book = assemble_offer_book(
            &[raw],
            "boredapeyachtclub",
            "ethereum",
            BAYC,
            1000,
        );
        assert_eq!(book.len(), 1);
        let offer = &book[0];
        assert_eq!(offer.currency, WETH);
        assert_eq!(offer.currency_symbol, "WETH");
        assert_eq!(offer.currency_decimals, 18);
        assert_eq!(offer.gross_wei, "5920000000000000000");
        assert_eq!(offer.fee_wei, "59200000000000000");
        assert_eq!(offer.net_wei, "5860800000000000000");
        assert_eq!(offer.gross_display, "5.92");
        assert_eq!(offer.fee_display, "0.0592");
        assert_eq!(offer.net_display, "5.8608");
        assert_eq!(offer.nft_contract, BAYC);
        assert_eq!(offer.remaining_quantity, 1);
        assert_eq!(offer.protocol_address, SEAPORT_V16_ADDRESS);
    }

    #[test]
    fn offer_book_requires_price_metadata_and_allows_rounded_units() {
        let mut missing = sample_offer_json("a", "100", "1", 1);
        missing.as_object_mut().unwrap().remove("price");
        assert!(assemble_offer_book(&[missing], "test-nft", "ethereum", NFT, 1000).is_empty());

        let mut fallback = sample_offer_json("c", "100", "1", 1);
        fallback["price_per_item"] = Value::Null;
        assert_eq!(
            assemble_offer_book(&[fallback], "test-nft", "ethereum", NFT, 1000).len(),
            1
        );

        let rounded = sample_offer_json("b", "100", "1", 3);
        let book = assemble_offer_book(&[rounded], "test-nft", "ethereum", NFT, 1000);
        assert_eq!(book.len(), 1);
        assert_eq!(book[0].gross_wei, "33");
        // Seaport rounds fee consideration UP on partial fills: ceil(1/3) = 1.
        assert_eq!(book[0].fee_wei, "1");
        assert_eq!(book[0].net_wei, "32");
    }

    #[test]
    fn offer_book_rejects_spoofed_seaport_and_huge_decimals() {
        let mut spoofed = sample_offer_json("s", "100", "1", 1);
        spoofed["protocol_address"] = json!("0x9999999999999999999999999999999999999999");
        assert!(assemble_offer_book(&[spoofed], "test-nft", "ethereum", NFT, 1000).is_empty());

        let mut huge_dec = sample_offer_json("d", "100", "1", 1);
        huge_dec["price_per_item"]["decimals"] = json!(100);
        assert!(assemble_offer_book(&[huge_dec], "test-nft", "ethereum", NFT, 1000).is_empty());
        // Direct format_units with oversized decimals must never panic.
        assert_eq!(format_units(U256::from(100u64), 100), "100");
    }

    #[test]
    fn encodes_and_validates_fulfill_advanced_order() {
        let sel = hex::encode(&keccak256(FULFILL_ADVANCED_ORDER_SIG.as_bytes())[..4]);
        assert_eq!(sel, "e7acab24");

        let offer_json = sample_offer_json("a", "1000000000000000000", "50000000000000000", 1);
        let book = assemble_offer_book(
            std::slice::from_ref(&offer_json),
            "test-nft",
            "ethereum",
            NFT,
            1000,
        );
        let (sales, _) = plan_offer_ladder(
            vec![HoldingCandidate {
                item_id: 1,
                wallet_id: 10,
                address: SELLER.into(),
                label: "W1".into(),
                chain_id: 1,
                contract: NFT.into(),
                token_id: "77".into(),
            }],
            &book,
            U256::ZERO,
        );
        let mut verified = sales[0].clone();
        verified.fulfiller_conduit_key = ZERO_BYTES32.into();
        verified.approved_operator = Some(SEAPORT_V16_ADDRESS.into());
        let sale = &verified;

        let fulfillment_payload = json!({
            "fulfillment_data": {
                "transaction": {
                    "function": "fulfillAdvancedOrder(((address,address,(uint8,address,uint256,uint256,uint256)[],(uint8,address,uint256,uint256,uint256,address)[],uint8,uint256,uint256,bytes32,uint256,bytes32,uint256),uint120,uint120,bytes,bytes),(uint256,uint8,uint256,uint256,bytes32[])[],bytes32,address)",
                    "chain": 1,
                    "to": SEAPORT_V16_ADDRESS,
                    "value": "0",
                    "calldata_suffix": "0xdeadbeef",
                    "input_data": {
                        "advancedOrder": {
                            "parameters": offer_json["protocol_data"]["parameters"],
                            "numerator": "1",
                            "denominator": "1",
                            "signature": "0x1234",
                            "extraData": "0x"
                        },
                        "criteriaResolvers": [{
                            "orderIndex": "0",
                            "side": 1,
                            "index": "0",
                            "identifier": "77",
                            "criteriaProof": []
                        }],
                        "fulfillerConduitKey": ZERO_BYTES32,
                        "recipient": SELLER
                    }
                }
            }
        });

        let cd = build_fulfillment_calldata(&fulfillment_payload, sale, 1000).unwrap();
        assert!(cd.starts_with("0xe7acab24"));
        assert!(cd.ends_with("deadbeef"));

        let prior = std::slice::from_ref(sale);
        assert_eq!(pin_preview(sale, prior).unwrap(), ZERO_BYTES32);
        let mut changed = sale.clone();
        changed.currency = NFT.into();
        assert!(pin_preview(&changed, prior).is_err());
        changed = sale.clone();
        changed.currency_decimals = 6;
        assert!(pin_preview(&changed, prior).is_err());
        changed = sale.clone();
        changed.net_wei = "1".into();
        assert!(pin_preview(&changed, prior).is_err());

        // UI round-trips must never carry proof of an operator approval.
        let preview: PlannedInstantSale =
            serde_json::from_value(serde_json::to_value(sale).unwrap()).unwrap();
        assert!(build_fulfillment_calldata(&fulfillment_payload, &preview, 1000).is_err());
        let mut proxy = fulfillment_payload.clone();
        proxy["fulfillment_data"]["transaction"]["input_data"]["fulfillerConduitKey"] =
            json!(seaport::OPENSEA_CONDUIT_KEY);
        assert!(build_fulfillment_calldata(&proxy, sale, 1000).is_err());
        let mut via_proxy = sale.clone();
        via_proxy.fulfiller_conduit_key = seaport::OPENSEA_CONDUIT_KEY.into();
        assert!(build_fulfillment_calldata(&proxy, &via_proxy, 1000).is_err());
        via_proxy.approved_operator = Some(seaport::OPENSEA_CONDUIT_ADDRESS.into());
        assert!(build_fulfillment_calldata(&proxy, &via_proxy, 1000).is_ok());

        // Reject future startTime
        let mut future_start = fulfillment_payload.clone();
        future_start["fulfillment_data"]["transaction"]["input_data"]["advancedOrder"]["parameters"]
            ["startTime"] = json!("1500");
        assert!(build_fulfillment_calldata(&future_start, sale, 1000).is_err());

        // Reject untrusted fulfillerConduitKey
        let mut bad_conduit = fulfillment_payload.clone();
        bad_conduit["fulfillment_data"]["transaction"]["input_data"]["fulfillerConduitKey"] =
            json!("0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        assert!(build_fulfillment_calldata(&bad_conduit, sale, 1000).is_err());
    }
}
