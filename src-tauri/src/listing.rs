//! OpenSea Seaport listings: prepare, approve, sign and submit.
//!
//! The signature is the only consent this flow records, so every order OpenSea
//! returns is checked against the request before it is signed: one offered
//! asset, a fixed price in the collection currency, the requested duration and
//! the wallet as offerer. Approvals are queued on the durable task engine as
//! `kind = "approval"` so they survive a restart like any other transaction.

use crate::error::{AppError, AppResult};
use crate::mint::{self, EnqueueArgs, MintTaskRow};
use crate::opensea::OpenSeaClient;
use crate::seaport::{self, OrderComponents, OrderFees, SeaportDomain};
use crate::transfer;
use crate::wallet;
use crate::wallet_store;
use alloy::primitives::U256;
use alloy::signers::local::PrivateKeySigner;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

const NATIVE_CURRENCY: &str = "0x0000000000000000000000000000000000000000";
const ZERO_BYTES32: &str = "0x0000000000000000000000000000000000000000000000000000000000000000";
const SET_APPROVAL_FOR_ALL: &str = "0xa22cb465";
const END_TIME_TOLERANCE_SEC: i64 = 5 * 60;
const MAX_ITEMS: usize = 500;
const PRICE_TOLERANCE_DENOMINATOR: u64 = 1_000_000;
/// Marketplace fee headroom (bps) added on top of declared collection royalties
/// when validating Seaport consideration fees; total fee is always capped <= 50%.
const MARKETPLACE_FEE_HEADROOM_BPS: u64 = 500;
const MAX_ALLOWED_FEE_BPS: u64 = 5_000;

fn malformed(msg: impl Into<String>) -> AppError {
    AppError::Invalid(format!("listing: {}", msg.into()))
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

fn parse_amount(value: &str) -> AppResult<U256> {
    let t = value.trim();
    let parsed = if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        U256::from_str_radix(hex, 16)
    } else {
        U256::from_str_radix(t, 10)
    };
    parsed.map_err(|_| malformed(format!("invalid integer: {value}")))
}

fn normalize_token_id(value: &str) -> AppResult<String> {
    Ok(parse_amount(value)?.to_string())
}

fn parse_decimal_units(input: &str, decimals: u32) -> AppResult<U256> {
    let s = input.trim();
    if s.is_empty() || s.len() > 96 {
        return Err(malformed("price is empty or too long"));
    }
    if s.matches('.').count() > 1 {
        return Err(malformed("price has more than one decimal point"));
    }
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    if !whole.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) {
        return Err(malformed("price must be a decimal number"));
    }
    if whole.is_empty() && frac.is_empty() {
        return Err(malformed("price is empty"));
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

fn format_units(value: U256, decimals: u32) -> String {
    if decimals == 0 {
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

fn unwrap_value(value: &Value) -> &Value {
    if let Value::Object(map) = value {
        if map.len() == 1 {
            if let Some(inner) = map.get("value") {
                return inner;
            }
        }
    }
    value
}

fn req_string(obj: &serde_json::Map<String, Value>, key: &str, field: &str) -> AppResult<String> {
    let value = obj
        .get(key)
        .map(unwrap_value)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| malformed(format!("{field} is missing")))?;
    Ok(value.to_string())
}

fn req_chain_id(obj: &serde_json::Map<String, Value>, key: &str, field: &str) -> AppResult<u64> {
    let value = obj
        .get(key)
        .map(unwrap_value)
        .ok_or_else(|| malformed(format!("{field} is missing")))?;
    let value = value
        .as_object()
        .and_then(|m| m.get("chainId"))
        .map(unwrap_value)
        .unwrap_or(value);
    let parsed = match value {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.parse::<u64>().ok(),
        _ => None,
    };
    parsed.ok_or_else(|| malformed(format!("{field} is invalid")))
}

fn req_obj<'a>(
    value: &'a Value,
    key: &str,
    field: &str,
) -> AppResult<&'a serde_json::Map<String, Value>> {
    value
        .get(key)
        .and_then(Value::as_object)
        .ok_or_else(|| malformed(format!("{field} is missing")))
}

#[derive(Clone, Debug, Serialize)]
pub struct ListingCurrency {
    pub address: String,
    pub symbol: String,
    pub decimals: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct CollectionFee {
    pub percent: f64,
    pub required: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct CollectionListingInfo {
    pub slug: String,
    pub name: String,
    pub chain: String,
    pub contract: String,
    pub currency: ListingCurrency,
    pub fees: Vec<CollectionFee>,
}

fn parse_fee(value: &Value) -> Option<CollectionFee> {
    let obj = value.as_object()?;
    let percent = match obj.get("fee")? {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.parse::<f64>().ok()?,
        _ => return None,
    };
    if !percent.is_finite() || percent < 0.0 {
        return None;
    }
    Some(CollectionFee {
        percent,
        required: obj
            .get("required")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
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
    let contract = req_string(first, "address", "collection contract")?;
    normalize_address(&contract, "collection contract")?;
    let chain = req_string(first, "chain", "collection chain")?;

    let fees = value
        .get("fees")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_fee).collect())
        .unwrap_or_default();

    let listing = value
        .get("pricing_currencies")
        .and_then(Value::as_object)
        .and_then(|m| m.get("listing_currency"))
        .and_then(Value::as_object);
    let address = listing
        .and_then(|m| m.get("address"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(NATIVE_CURRENCY)
        .to_string();
    normalize_address(&address, "listing currency")?;
    let symbol = listing
        .and_then(|m| m.get("symbol"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("ETH")
        .to_string();
    let decimals = listing
        .and_then(|m| m.get("decimals"))
        .and_then(|v| match v {
            Value::Number(n) => n.as_u64(),
            Value::String(s) => s.parse::<u64>().ok(),
            _ => None,
        })
        .unwrap_or(18);
    if decimals > 36 {
        return Err(malformed("listing currency decimals out of range"));
    }

    Ok(CollectionListingInfo {
        slug: slug.to_string(),
        name: value
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(slug)
            .to_string(),
        chain,
        contract: contract.to_lowercase(),
        currency: ListingCurrency {
            address: address.to_lowercase(),
            symbol,
            decimals: decimals as u32,
        },
        fees,
    })
}

async fn fetch_collection_info(
    client: &OpenSeaClient,
    slug: &str,
) -> AppResult<CollectionListingInfo> {
    let value = client
        .rest_get_json(&format!("/collections/{slug}"))
        .await?;
    parse_collection_info(slug, &value)
}

#[derive(Clone, Debug, Serialize)]
pub struct PlannedApproval {
    pub wallet_id: i64,
    pub address: String,
    pub label: String,
    pub chain_id: i64,
    pub from: String,
    pub to: String,
    pub data: String,
    pub value: String,
    pub contract: String,
    pub token_id: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct PlannedOrder {
    pub wallet_id: i64,
    pub address: String,
    pub label: String,
    pub chain_id: i64,
    pub chain: String,
    pub contract: String,
    pub token_id: String,
    pub protocol_address: String,
    pub price_wei: String,
    pub fee_wei: String,
    pub net_wei: String,
    pub price_display: String,
    pub fee_display: String,
    pub net_display: String,
    pub fee_recipients: Vec<String>,
    pub end_time: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct PlannedWallet {
    pub wallet_id: i64,
    pub address: String,
    pub label: String,
    pub chain_id: i64,
    pub approvals: Vec<PlannedApproval>,
    pub orders: Vec<PlannedOrder>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ListingPlan {
    pub collection: CollectionListingInfo,
    pub price_wei: String,
    pub price_display: String,
    pub duration_days: u32,
    pub end_time: i64,
    pub wallets: Vec<PlannedWallet>,
}

struct FetchedOrder {
    preview: PlannedOrder,
    domain: SeaportDomain,
    leaf: OrderComponents,
}

struct FetchedWallet {
    wallet_id: i64,
    address: String,
    label: String,
    approvals: Vec<PlannedApproval>,
    orders: Vec<FetchedOrder>,
}

struct FetchedPlan {
    plan: ListingPlan,
    wallets: Vec<FetchedWallet>,
}

fn parse_set_approval_for_all_operator(data: &str) -> AppResult<String> {
    let clean = data.trim().to_ascii_lowercase();
    if clean.len() != 138
        || !clean.starts_with(SET_APPROVAL_FOR_ALL)
        || !clean[2..].chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err(malformed(
            "approval calldata must be exact setApprovalForAll(address,bool)",
        ));
    }
    let hex_body = &clean[2..];
    // Word 1 (bytes 4..36): 12 zero bytes + 20-byte operator address
    if !hex_body[8..32].bytes().all(|b| b == b'0') {
        return Err(malformed("approval operator word has non-zero upper bytes"));
    }
    let operator = format!("0x{}", &hex_body[32..72]);
    if operator == NATIVE_CURRENCY {
        return Err(malformed("approval operator cannot be the zero address"));
    }
    // Word 2 (bytes 36..68): bool approved == true (0x...0001)
    if !hex_body[72..135].bytes().all(|b| b == b'0') || &hex_body[135..136] != "1" {
        return Err(malformed("approval calldata does not set approved=true"));
    }
    Ok(operator)
}

fn max_fee_bps_for_collection(fees: &[CollectionFee]) -> u64 {
    let declared_bps: u64 = fees
        .iter()
        .filter(|f| f.percent.is_finite() && f.percent > 0.0)
        .map(|f| (f.percent * 100.0).ceil() as u64)
        .fold(0u64, |acc, v| acc.saturating_add(v));
    declared_bps
        .saturating_add(MARKETPLACE_FEE_HEADROOM_BPS)
        .clamp(MARKETPLACE_FEE_HEADROOM_BPS, MAX_ALLOWED_FEE_BPS)
}

fn assert_order_economics(
    leaf: &OrderComponents,
    fees: &OrderFees,
    quantity: U256,
    price_wei: U256,
    currency: &str,
    expected_standard: &str,
    max_fee_bps: u64,
) -> AppResult<()> {
    let [offer] = leaf.offer.as_slice() else {
        return Err(malformed(format!(
            "OpenSea offered {} assets, expected one",
            leaf.offer.len()
        )));
    };
    if parse_amount(&offer.start_amount)? != quantity
        || parse_amount(&offer.end_amount)? != quantity
    {
        return Err(malformed("OpenSea built the wrong quantity"));
    }
    let expected_offer_type = if expected_standard.eq_ignore_ascii_case("erc1155") {
        3u8
    } else {
        2u8
    };
    if offer.item_type != expected_offer_type {
        return Err(malformed(format!(
            "order offers itemType {}, expected {expected_offer_type} ({expected_standard})",
            offer.item_type
        )));
    }
    let expected_cons_type = if currency.eq_ignore_ascii_case(NATIVE_CURRENCY) {
        0u8
    } else {
        1u8
    };
    for item in &leaf.consideration {
        if item.item_type != expected_cons_type {
            return Err(malformed(format!(
                "consideration itemType {} does not match currency type {expected_cons_type}",
                item.item_type
            )));
        }
        if !parse_amount(&item.identifier_or_criteria)?.is_zero() {
            return Err(malformed(
                "currency consideration item must have identifier 0",
            ));
        }
        if !item.token.eq_ignore_ascii_case(currency) {
            return Err(malformed(format!(
                "order is paid in {}, expected {currency}",
                item.token
            )));
        }
        if parse_amount(&item.start_amount)? != parse_amount(&item.end_amount)? {
            return Err(malformed("order pays out a declining amount"));
        }
    }

    let expected = price_wei
        .checked_mul(quantity)
        .ok_or_else(|| malformed("expected price overflow"))?;
    let tolerance = expected / U256::from(PRICE_TOLERANCE_DENOMINATOR);
    let drift = if fees.gross_wei >= expected {
        fees.gross_wei - expected
    } else {
        expected - fees.gross_wei
    };
    if drift > tolerance {
        return Err(malformed(format!(
            "OpenSea priced the order at {} wei, expected {} wei",
            fees.gross_wei, expected
        )));
    }
    if fees.net_wei.is_zero() {
        return Err(malformed("order pays zero net proceeds to seller"));
    }
    let scaled_fee = fees
        .fee_wei
        .checked_mul(U256::from(10_000u64))
        .ok_or_else(|| malformed("fee ratio overflow"))?;
    let max_fee_scaled = fees
        .gross_wei
        .checked_mul(U256::from(max_fee_bps))
        .ok_or_else(|| malformed("fee cap overflow"))?;
    if scaled_fee > max_fee_scaled {
        return Err(malformed(format!(
            "order fees exceed the allowed cap ({max_fee_bps} bps)"
        )));
    }
    Ok(())
}

struct WalletPlanCtx<'a> {
    wallet_id: i64,
    address: &'a str,
    label: &'a str,
    chain_id: i64,
    contract: &'a str,
    chain: &'a str,
    price_wei: U256,
    currency: &'a str,
    decimals: u32,
    end_time: i64,
    max_fee_bps: u64,
}

fn plan_wallet(
    ctx: &WalletPlanCtx<'_>,
    steps: &[Value],
    items: &[&transfer::CachedNft],
) -> AppResult<(Vec<PlannedApproval>, Vec<FetchedOrder>)> {
    let mut approvals = Vec::new();
    let mut seen_approvals: HashSet<(String, String)> = HashSet::new();
    let mut orders: HashMap<String, FetchedOrder> = HashMap::new();

    for step in steps {
        if let Some(approval) = step.get("itemApprovalAction").filter(|v| v.is_object()) {
            let tx = req_obj(approval, "transaction", "approval transaction")?;
            let asset = req_obj(approval, "assetIdentifier", "approval asset")?;
            let to = req_string(tx, "to", "approval target")?;
            let data = req_string(tx, "data", "approval data")?;
            let value = req_string(tx, "value", "approval value")?;
            let from = req_string(tx, "from", "approval sender")?;
            let chain = req_chain_id(tx, "chainIdentifier", "approval chain")?;
            let asset_contract = req_string(asset, "contractAddress", "approval contract")?;
            let asset_token = req_string(asset, "tokenId", "approval token id")?;

            if chain != ctx.chain_id as u64 {
                return Err(malformed(format!(
                    "approval is for chain {chain}, expected {}",
                    ctx.chain_id
                )));
            }
            if !to.eq_ignore_ascii_case(ctx.contract) || !to.eq_ignore_ascii_case(&asset_contract) {
                return Err(malformed("approval target is not the selected collection"));
            }
            let _operator = parse_set_approval_for_all_operator(&data)?;
            if !parse_amount(&value)?.is_zero() {
                return Err(malformed("approval is not free"));
            }
            if !from.eq_ignore_ascii_case(ctx.address) {
                return Err(malformed("approval sender is not the selected wallet"));
            }

            let to_low = to.to_lowercase();
            let data_low = data.trim().to_ascii_lowercase();
            if seen_approvals.insert((to_low.clone(), data_low.clone())) {
                approvals.push(PlannedApproval {
                    wallet_id: ctx.wallet_id,
                    address: ctx.address.to_string(),
                    label: ctx.label.to_string(),
                    chain_id: ctx.chain_id,
                    from: from.to_lowercase(),
                    to: to_low,
                    data: data_low,
                    value,
                    contract: asset_contract.to_lowercase(),
                    token_id: normalize_token_id(&asset_token)?,
                });
            }
            continue;
        }

        let Some(listings) = step.get("createListingsAction").filter(|v| v.is_object()) else {
            return Err(malformed("unknown listing action step"));
        };
        let signature_request = req_obj(listings, "signatureRequest", "signature request")?;
        let message = req_string(signature_request, "message", "signature message")?;
        let signature_chain =
            req_chain_id(signature_request, "chainIdentifier", "signature chain")?;
        if signature_chain != ctx.chain_id as u64 {
            return Err(malformed(format!(
                "orders are for chain {signature_chain}, expected {}",
                ctx.chain_id
            )));
        }

        let protocol_address = listings
            .get("orders")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(Value::as_object)
            .ok_or_else(|| malformed("protocol address is missing"))
            .and_then(|obj| req_string(obj, "protocolAddress", "protocol address"))?;
        let protocol_address = normalize_address(&protocol_address, "protocol address")?;
        if !seaport::is_canonical_seaport(&protocol_address) {
            return Err(malformed(format!(
                "unsupported Seaport protocol address: {protocol_address}"
            )));
        }

        let (domain, leaves) = seaport::parse_typed_data(&message)?;
        if domain.name != "Seaport" {
            return Err(malformed(format!(
                "unexpected EIP-712 domain name: {}",
                domain.name
            )));
        }
        if !domain
            .verifying_contract
            .eq_ignore_ascii_case(&protocol_address)
        {
            return Err(malformed(
                "EIP-712 verifyingContract does not match Seaport protocolAddress",
            ));
        }
        if domain.chain_id != ctx.chain_id as u64 {
            return Err(malformed(format!(
                "orders are signed for chain {}, expected {}",
                domain.chain_id, ctx.chain_id
            )));
        }

        for leaf in leaves {
            if !leaf.offerer.eq_ignore_ascii_case(ctx.address) {
                return Err(malformed("order offerer is not the selected wallet"));
            }
            let leaf_end = i64::try_from(
                u64::try_from(parse_amount(&leaf.end_time)?)
                    .map_err(|_| malformed("order end time is out of range"))?,
            )
            .map_err(|_| malformed("order end time is out of range"))?;
            if (leaf_end - ctx.end_time).abs() > END_TIME_TOLERANCE_SEC {
                return Err(malformed("OpenSea did not apply the requested duration"));
            }

            let (leaf_contract, leaf_token) = seaport::order_token(&leaf)?;
            let Some(item) = items.iter().find(|nft| {
                nft.contract.eq_ignore_ascii_case(&leaf_contract)
                    && normalize_token_id(&nft.token_id)
                        .map(|id| id == leaf_token)
                        .unwrap_or(false)
            }) else {
                continue;
            };
            let key = format!("{}:{}", leaf_contract.to_lowercase(), leaf_token);
            if orders.contains_key(&key) {
                return Err(malformed(format!(
                    "OpenSea returned two orders for token #{}",
                    item.token_id
                )));
            }

            let fees = seaport::split_consideration(&leaf)?;
            assert_order_economics(
                &leaf,
                &fees,
                U256::from(1u64),
                ctx.price_wei,
                ctx.currency,
                &item.standard,
                ctx.max_fee_bps,
            )?;

            let preview = PlannedOrder {
                wallet_id: ctx.wallet_id,
                address: ctx.address.to_string(),
                label: ctx.label.to_string(),
                chain_id: ctx.chain_id,
                chain: ctx.chain.to_string(),
                contract: leaf_contract.to_lowercase(),
                token_id: leaf_token,
                protocol_address: protocol_address.clone(),
                price_wei: fees.gross_wei.to_string(),
                fee_wei: fees.fee_wei.to_string(),
                net_wei: fees.net_wei.to_string(),
                price_display: format_units(fees.gross_wei, ctx.decimals),
                fee_display: format_units(fees.fee_wei, ctx.decimals),
                net_display: format_units(fees.net_wei, ctx.decimals),
                fee_recipients: fees.fee_recipients.clone(),
                end_time: leaf_end,
            };
            orders.insert(
                key,
                FetchedOrder {
                    preview,
                    domain: domain.clone(),
                    leaf,
                },
            );
        }
    }

    for item in items {
        let key = format!(
            "{}:{}",
            item.contract.to_lowercase(),
            normalize_token_id(&item.token_id)?
        );
        if !orders.contains_key(&key) {
            return Err(malformed(format!(
                "OpenSea returned no order for token #{}",
                item.token_id
            )));
        }
    }

    // If every planned order uses ZERO_BYTES32 conduit, the approval operator
    // must be the Seaport protocol contract itself (non-zero conduit keys are
    // additionally verified on-chain via ConduitController in fetch_plan).
    let zero_conduit_protocols: HashSet<String> = orders
        .values()
        .filter(|o| o.leaf.conduit_key.eq_ignore_ascii_case(ZERO_BYTES32))
        .map(|o| o.preview.protocol_address.clone())
        .collect();
    let has_non_zero_conduit = orders
        .values()
        .any(|o| !o.leaf.conduit_key.eq_ignore_ascii_case(ZERO_BYTES32));
    if !has_non_zero_conduit {
        for approval in &approvals {
            let op = parse_set_approval_for_all_operator(&approval.data)?;
            if !zero_conduit_protocols.contains(&op) {
                return Err(malformed(format!(
                    "approval operator {op} is not the Seaport protocol contract"
                )));
            }
        }
    }

    Ok((approvals, orders.into_values().collect()))
}

async fn fetch_plan(item_ids: Vec<i64>, price: &str, duration_days: u32) -> AppResult<FetchedPlan> {
    if !crate::vault::is_unlocked()? {
        return Err(AppError::VaultLocked);
    }
    if duration_days == 0 || duration_days > 365 {
        return Err(malformed("duration must be between 1 and 365 days"));
    }

    let mut ids = item_ids;
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Err(malformed("select at least one NFT"));
    }
    if ids.len() > MAX_ITEMS {
        return Err(malformed(format!("at most {MAX_ITEMS} NFTs per batch")));
    }
    let cached = transfer::load_cached_nfts(&ids)?;
    let items = ids
        .iter()
        .map(|id| {
            cached
                .get(id)
                .ok_or_else(|| AppError::NotFound(format!("cached NFT #{id}")))
        })
        .collect::<AppResult<Vec<_>>>()?;

    let mut collections = HashSet::new();
    for item in &items {
        collections.insert((item.chain_id, item.contract.to_lowercase()));
    }
    if collections.len() != 1 {
        return Err(malformed("select NFTs from one collection at a time"));
    }
    let (chain_id, contract) = collections.into_iter().next().unwrap();
    if chain_id <= 0 {
        return Err(malformed("invalid chain id"));
    }

    let client = OpenSeaClient::new()?;
    let resolved = client
        .resolve_collection(&contract, Some(chain_id as u64))
        .await?
        .ok_or_else(|| malformed("collection not found on OpenSea"))?;
    if resolved.chain_identifier.is_empty() {
        return Err(malformed(
            "OpenSea did not return a chain for the collection",
        ));
    }
    let collection = fetch_collection_info(&client, &resolved.slug).await?;
    if !collection
        .chain
        .eq_ignore_ascii_case(&resolved.chain_identifier)
    {
        return Err(malformed("collection chain mismatch"));
    }
    // A collection can expose several contracts; keep the one the selected
    // tokens actually belong to rather than assuming contracts[0].
    let mut collection = collection;
    collection.contract = contract.to_lowercase();

    let price_wei = parse_decimal_units(price, collection.currency.decimals)?;
    if price_wei.is_zero() {
        return Err(malformed("price must be greater than zero"));
    }
    let end_time = chrono::Utc::now().timestamp() + i64::from(duration_days) * 86_400;
    let end_iso = chrono::DateTime::<chrono::Utc>::from_timestamp(end_time, 0)
        .ok_or_else(|| malformed("invalid end time"))?
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let price_amount = format_units(price_wei, collection.currency.decimals);

    let mut by_wallet: BTreeMap<i64, Vec<&transfer::CachedNft>> = BTreeMap::new();
    for item in &items {
        by_wallet.entry(item.wallet_id).or_default().push(item);
    }

    let max_fee_bps = max_fee_bps_for_collection(&collection.fees);
    let mut resolved_operators: HashMap<(String, String), String> = HashMap::new();
    let chain_rpc_fallback: Option<String> = crate::chain::list_chains()
        .ok()
        .and_then(|cs| cs.into_iter().find(|c| c.chain_id == chain_id))
        .map(|c| c.rpc_url);

    let mut wallets = Vec::with_capacity(by_wallet.len());
    for (wallet_id, wallet_items) in by_wallet {
        let wallet = wallet_store::get_wallet(wallet_id)?;
        let address = normalize_address(&wallet.address, "wallet address")?;
        let body_items: Vec<Value> = wallet_items
            .iter()
            .map(|nft| {
                json!({
                    "chain": resolved.chain_identifier,
                    "contract": nft.contract,
                    "token_id": nft.token_id,
                    "quantity": 1,
                    "price": {
                        "amount": price_amount,
                        "currency": collection.currency.address,
                    },
                    "end_time": end_iso,
                })
            })
            .collect();
        let body = json!({
            "address": wallet.address,
            "items": body_items,
        });
        let response = client.rest_post_json("/listings/actions", &body).await?;
        let steps = response
            .get("steps")
            .and_then(Value::as_array)
            .ok_or_else(|| malformed("OpenSea returned no listing steps"))?;
        let ctx = WalletPlanCtx {
            wallet_id,
            address: &address,
            label: &wallet.label,
            chain_id,
            contract: &contract,
            chain: &resolved.chain_identifier,
            price_wei,
            currency: &collection.currency.address,
            decimals: collection.currency.decimals,
            end_time,
            max_fee_bps,
        };
        let (approvals, orders) = plan_wallet(&ctx, steps, &wallet_items)?;

        // Verify every requested setApprovalForAll operator on-chain against
        // Seaport's ConduitController so a compromised API cannot request
        // collection approval for an attacker contract.
        if !approvals.is_empty() {
            let mut allowed_ops: HashSet<String> = HashSet::new();
            let fallback_rpc = chain_rpc_fallback.as_deref().unwrap_or("");
            for order in &orders {
                let op_key = (
                    order.preview.protocol_address.clone(),
                    order.leaf.conduit_key.to_ascii_lowercase(),
                );
                let resolved_op = if let Some(cached_op) = resolved_operators.get(&op_key) {
                    cached_op.clone()
                } else {
                    let op = crate::instant_sell::resolve_conduit_operator_chain(
                        chain_id,
                        fallback_rpc,
                        &order.preview.protocol_address,
                        &order.leaf.conduit_key,
                    )
                    .await?;
                    resolved_operators.insert(op_key, op.clone());
                    op
                };
                allowed_ops.insert(resolved_op);
            }
            for approval in &approvals {
                let op = parse_set_approval_for_all_operator(&approval.data)?;
                if !allowed_ops.contains(&op) {
                    return Err(malformed(format!(
                        "approval operator {op} does not match the order's verified Seaport conduit"
                    )));
                }
            }
        }

        wallets.push(FetchedWallet {
            wallet_id,
            address,
            label: wallet.label,
            approvals,
            orders,
        });
    }

    let public_wallets = wallets
        .iter()
        .map(|wallet| PlannedWallet {
            wallet_id: wallet.wallet_id,
            address: wallet.address.clone(),
            label: wallet.label.clone(),
            chain_id,
            approvals: wallet.approvals.clone(),
            orders: wallet
                .orders
                .iter()
                .map(|order| order.preview.clone())
                .collect(),
        })
        .collect();

    Ok(FetchedPlan {
        plan: ListingPlan {
            collection: collection.clone(),
            price_wei: price_wei.to_string(),
            price_display: format!("{} {}", price_amount, collection.currency.symbol),
            duration_days,
            end_time,
            wallets: public_wallets,
        },
        wallets,
    })
}

pub async fn prepare(
    item_ids: Vec<i64>,
    price: String,
    duration_days: u32,
) -> AppResult<ListingPlan> {
    Ok(fetch_plan(item_ids, &price, duration_days).await?.plan)
}

pub async fn enqueue_approvals(
    item_ids: Vec<i64>,
    price: String,
    duration_days: u32,
) -> AppResult<Vec<MintTaskRow>> {
    let fetched = fetch_plan(item_ids, &price, duration_days).await?;
    let mut out = Vec::new();
    let mut seen: HashSet<(i64, i64, String, String)> = HashSet::new();
    for wallet in &fetched.wallets {
        for approval in &wallet.approvals {
            let dedup_key = (
                approval.wallet_id,
                approval.chain_id,
                approval.contract.to_ascii_lowercase(),
                approval.data.to_ascii_lowercase(),
            );
            if !seen.insert(dedup_key) {
                continue;
            }
            let args = EnqueueArgs {
                wallet_id: approval.wallet_id,
                chain_id: approval.chain_id,
                contract: approval.contract.clone(),
                quantity: 1,
                value_wei: Some("0".into()),
                is_hex: true,
                calldata: Some(approval.data.clone()),
                mode: Some("execute".into()),
                ..Default::default()
            };
            out.push(mint::enqueue_inner(args, "pending", "approval")?);
        }
    }
    if !out.is_empty() {
        wallet_store::log_activity(
            "listing.approve",
            &format!("Queued {} collection approval(s)", out.len()),
            None,
            true,
        );
    }
    Ok(out)
}

#[derive(Clone, Debug, Serialize)]
pub struct ListingSubmitResult {
    pub wallet_id: i64,
    pub address: String,
    pub contract: String,
    pub token_id: String,
    pub order_hash: Option<String>,
    pub error: Option<String>,
}

pub async fn submit(
    item_ids: Vec<i64>,
    price: String,
    duration_days: u32,
) -> AppResult<Vec<ListingSubmitResult>> {
    let fetched = fetch_plan(item_ids, &price, duration_days).await?;
    let pending: Vec<&str> = fetched
        .wallets
        .iter()
        .filter(|wallet| !wallet.approvals.is_empty())
        .map(|wallet| wallet.address.as_str())
        .collect();
    if !pending.is_empty() {
        return Err(malformed(format!(
            "collection approval still required for {}",
            pending.join(", ")
        )));
    }

    let mut signers: HashMap<i64, PrivateKeySigner> = HashMap::new();
    for wallet in &fetched.wallets {
        let (nonce, ct) = wallet_store::key_material(wallet.wallet_id)?;
        let signer = wallet::load_signer(&nonce, &ct)?;
        if !signer
            .address()
            .to_string()
            .eq_ignore_ascii_case(&wallet.address)
        {
            return Err(AppError::Crypto(
                "signer does not match the wallet address".into(),
            ));
        }
        signers.insert(wallet.wallet_id, signer);
    }

    let client = OpenSeaClient::new()?;
    let mut results = Vec::new();
    for wallet in &fetched.wallets {
        let signer = signers
            .get(&wallet.wallet_id)
            .ok_or_else(|| AppError::Crypto("missing signer".into()))?;
        for order in &wallet.orders {
            let preview = &order.preview;
            let response = match seaport::sign_order(signer, &order.domain, &order.leaf) {
                Ok(signature) => {
                    let body = json!({
                        "parameters": seaport::to_parameters(&order.leaf),
                        "protocol_address": preview.protocol_address,
                        "signature": signature,
                    });
                    client
                        .rest_post_json(
                            &format!("/orders/{}/seaport/listings", preview.chain),
                            &body,
                        )
                        .await
                }
                Err(e) => Err(e),
            };
            match response {
                Ok(value) => results.push(ListingSubmitResult {
                    wallet_id: preview.wallet_id,
                    address: preview.address.clone(),
                    contract: preview.contract.clone(),
                    token_id: preview.token_id.clone(),
                    order_hash: value
                        .get("order_hash")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    error: None,
                }),
                Err(e) => results.push(ListingSubmitResult {
                    wallet_id: preview.wallet_id,
                    address: preview.address.clone(),
                    contract: preview.contract.clone(),
                    token_id: preview.token_id.clone(),
                    order_hash: None,
                    error: Some(e.to_string()),
                }),
            }
        }
    }

    let ok = results.iter().filter(|r| r.error.is_none()).count();
    wallet_store::log_activity(
        "listing.submit",
        &format!("Signed and submitted {ok}/{} listing(s)", results.len()),
        None,
        ok == results.len(),
    );
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_decimal_prices() {
        assert_eq!(
            parse_decimal_units("0.1", 18).unwrap(),
            U256::from(100_000_000_000_000_000u64)
        );
        assert_eq!(
            parse_decimal_units("1", 18).unwrap(),
            U256::from(1_000_000_000_000_000_000u64)
        );
        assert_eq!(
            parse_decimal_units("0.000000000000000001", 18).unwrap(),
            U256::from(1u64)
        );
        assert!(parse_decimal_units("0.0000000000000000001", 18).is_err());
        assert!(parse_decimal_units("1.2.3", 18).is_err());
        assert!(parse_decimal_units("", 18).is_err());
    }

    #[test]
    fn formats_units_round_trip() {
        assert_eq!(
            format_units(U256::from(1_500_000_000_000_000_000u64), 18),
            "1.5"
        );
        assert_eq!(format_units(U256::from(1u64), 18), "0.000000000000000001");
        assert_eq!(format_units(U256::from(0u64), 18), "0");
        assert_eq!(format_units(U256::from(42u64), 0), "42");
    }

    #[test]
    fn parses_collection_listing_info() {
        let raw = json!({
            "name": "Test Collection",
            "contracts": [{"address": "0x2222222222222222222222222222222222222222", "chain": "base"}],
            "fees": [{"fee": 2.5, "required": true}],
            "pricing_currencies": {
                "listing_currency": {
                    "address": "0x0000000000000000000000000000000000000000",
                    "symbol": "ETH",
                    "decimals": 18
                }
            }
        });
        let info = parse_collection_info("test", &raw).unwrap();
        assert_eq!(info.chain, "base");
        assert_eq!(info.currency.symbol, "ETH");
        assert_eq!(info.fees.len(), 1);
        assert!((info.fees[0].percent - 2.5).abs() < f64::EPSILON);
    }

    fn sample_leaf() -> OrderComponents {
        seaport::parse_order_components(&json!({
            "offerer": "0x1111111111111111111111111111111111111111",
            "zone": "0x0000000000000000000000000000000000000000",
            "offer": [{
                "itemType": 2,
                "token": "0x2222222222222222222222222222222222222222",
                "identifierOrCriteria": "42",
                "startAmount": "1",
                "endAmount": "1"
            }],
            "consideration": [{
                "itemType": 0,
                "token": "0x0000000000000000000000000000000000000000",
                "identifierOrCriteria": "0",
                "startAmount": "1000000000000000000",
                "endAmount": "1000000000000000000",
                "recipient": "0x1111111111111111111111111111111111111111"
            }],
            "orderType": 0,
            "startTime": "1700000000",
            "endTime": "1700086400",
            "zoneHash": "0x0000000000000000000000000000000000000000000000000000000000000000",
            "salt": "1",
            "conduitKey": "0x0000007b02230091a7ed01230072f7006a004d60a8d4e71d599b8104250f0000",
            "counter": "0"
        }))
        .unwrap()
    }

    #[test]
    fn accepts_expected_price_and_rejects_drift() {
        let leaf = sample_leaf();
        let fees = seaport::split_consideration(&leaf).unwrap();
        let price = U256::from(1_000_000_000_000_000_000u64);
        assert!(assert_order_economics(
            &leaf,
            &fees,
            U256::from(1u64),
            price,
            NATIVE_CURRENCY,
            "erc721",
            1_000,
        )
        .is_ok());
        assert!(assert_order_economics(
            &leaf,
            &fees,
            U256::from(1u64),
            price * U256::from(2u64),
            NATIVE_CURRENCY,
            "erc721",
            1_000,
        )
        .is_err());

        // Reject wrong consideration itemType (e.g. ERC-20 type 1 for native currency)
        let mut bad_type = leaf.clone();
        bad_type.consideration[0].item_type = 1;
        assert!(assert_order_economics(
            &bad_type,
            &fees,
            U256::from(1u64),
            price,
            NATIVE_CURRENCY,
            "erc721",
            1_000,
        )
        .is_err());

        // Reject excessive fee drain (> max_fee_bps)
        let mut drained = leaf.clone();
        drained.consideration[0].start_amount = "100000000000000000".into();
        drained.consideration[0].end_amount = "100000000000000000".into();
        drained.consideration.push(seaport::ConsiderationItem {
            item_type: 0,
            token: NATIVE_CURRENCY.into(),
            identifier_or_criteria: "0".into(),
            start_amount: "900000000000000000".into(),
            end_amount: "900000000000000000".into(),
            recipient: "0x9999999999999999999999999999999999999999".into(),
        });
        let drained_fees = seaport::split_consideration(&drained).unwrap();
        assert!(assert_order_economics(
            &drained,
            &drained_fees,
            U256::from(1u64),
            price,
            NATIVE_CURRENCY,
            "erc721",
            1_000,
        )
        .is_err());

        // Accept ERC-1155 offer itemType = 3
        let mut erc1155 = leaf.clone();
        erc1155.offer[0].item_type = 3;
        assert!(assert_order_economics(
            &erc1155,
            &fees,
            U256::from(1u64),
            price,
            NATIVE_CURRENCY,
            "erc1155",
            1_000,
        )
        .is_ok());
    }

    #[test]
    fn plans_approval_and_order_envelopes() {
        let address = "0x1111111111111111111111111111111111111111";
        let contract = "0x2222222222222222222222222222222222222222";
        let protocol = "0x0000000000000068F116a894984e2DB1123eB395";
        let approval_data =
            crate::instant_sell::encode_set_approval_for_all(seaport::OPENSEA_CONDUIT_ADDRESS, true)
                .unwrap();
        let leaf = sample_leaf();
        let typed = json!({
            "primaryType": "OrderComponents",
            "domain": {
                "name": "Seaport",
                "version": "1.6",
                "chainId": 8453,
                "verifyingContract": protocol,
            },
            "message": serde_json::to_value(&leaf).unwrap(),
        });
        let steps = vec![
            json!({
                "itemApprovalAction": {
                    "transaction": {
                        "to": contract,
                        "data": approval_data,
                        "value": "0",
                        "from": address,
                        "chainIdentifier": { "chainId": 8453 },
                    },
                    "assetIdentifier": {
                        "contractAddress": contract,
                        "tokenId": "42",
                    },
                }
            }),
            // Duplicate approval step for the same contract/data must be deduplicated.
            json!({
                "itemApprovalAction": {
                    "transaction": {
                        "to": contract,
                        "data": approval_data,
                        "value": "0",
                        "from": address,
                        "chainIdentifier": { "chainId": 8453 },
                    },
                    "assetIdentifier": {
                        "contractAddress": contract,
                        "tokenId": "42",
                    },
                }
            }),
            json!({
                "createListingsAction": {
                    "signatureRequest": {
                        "message": serde_json::to_string(&typed).unwrap(),
                        "chainIdentifier": { "chainId": 8453 },
                    },
                    "orders": [{ "protocolAddress": protocol }],
                }
            }),
        ];
        let nft = transfer::CachedNft {
            wallet_id: 1,
            chain_id: 8453,
            contract: contract.to_string(),
            token_id: "42".into(),
            standard: "erc721".into(),
            quantity: 1,
        };
        let items = vec![&nft];
        let normalized = normalize_address(address, "wallet address").unwrap();
        let ctx = WalletPlanCtx {
            wallet_id: 1,
            address: &normalized,
            label: "wallet",
            chain_id: 8453,
            contract,
            chain: "base",
            price_wei: U256::from(1_000_000_000_000_000_000u64),
            currency: NATIVE_CURRENCY,
            decimals: 18,
            end_time: 1_700_086_400,
            max_fee_bps: 1_000,
        };
        let (approvals, orders) = plan_wallet(&ctx, &steps, &items).unwrap();
        assert_eq!(approvals.len(), 1);
        assert_eq!(approvals[0].address, address);
        assert_eq!(approvals[0].contract, contract);
        assert_eq!(orders.len(), 1);
        assert_eq!(orders[0].preview.address, address);
        assert_eq!(orders[0].preview.token_id, "42");
        assert_eq!(orders[0].preview.net_display, "1");
        assert_eq!(orders[0].preview.protocol_address, protocol.to_lowercase());

        // Reject spoofed protocol address
        let mut spoofed_steps = steps.clone();
        spoofed_steps[2]["createListingsAction"]["orders"][0]["protocolAddress"] =
            json!("0x9999999999999999999999999999999999999999");
        assert!(plan_wallet(&ctx, &spoofed_steps, &items).is_err());

        // Reject truncated/malformed approval calldata
        let mut bad_approval_steps = steps.clone();
        bad_approval_steps[0]["itemApprovalAction"]["transaction"]["data"] = json!("0xa22cb465");
        assert!(plan_wallet(&ctx, &bad_approval_steps, &items).is_err());
    }
}
