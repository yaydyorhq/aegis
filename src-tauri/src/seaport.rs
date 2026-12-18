//! Seaport EIP-712 order hashing and signing.
//!
//! OpenSea's listing API hands back a typed-data payload for each order. The
//! payload is signed locally with the wallet key and the signature is posted
//! back; nothing here touches the chain. Only the canonical
//! `OrderComponents` leaf is signed, even when the wire payload wraps several
//! leaves in a `BulkOrder` tree — each leaf is submitted as its own order.

use crate::error::{AppError, AppResult};
use alloy::primitives::{keccak256, Address, B256, U256};
use alloy::signers::local::PrivateKeySigner;
use alloy::signers::SignerSync;
use serde::Serialize;
use serde_json::{json, Value};

pub const SEAPORT_V16_ADDRESS: &str = "0x0000000000000068f116a894984e2db1123eb395";
pub const SEAPORT_V15_ADDRESS: &str = "0x00000000000000adc04c56bf30ac9d3c0aaf14dc";
pub const OPENSEA_CONDUIT_KEY: &str =
    "0x0000007b02230091a7ed01230072f7006a004d60a8d4e71d599b8104250f0000";
#[cfg(test)]
pub const OPENSEA_CONDUIT_ADDRESS: &str = "0x1e0049783f008a0085193e00003d00cd54003c71";

/// Canonical Seaport exchange deployments (v1.6 and v1.5) shared across EVM
/// chains via CREATE2. Rejecting arbitrary protocol addresses prevents spoofed
/// order/conduit targets from hijacking `setApprovalForAll` or EIP-712 signing.
pub fn is_canonical_seaport(addr: &str) -> bool {
    addr.eq_ignore_ascii_case(SEAPORT_V16_ADDRESS)
        || addr.eq_ignore_ascii_case(SEAPORT_V15_ADDRESS)
}

const DOMAIN_TYPE: &str =
    "EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)";
const ORDER_TYPE: &str = "OrderComponents(address offerer,address zone,OfferItem[] offer,ConsiderationItem[] consideration,uint8 orderType,uint256 startTime,uint256 endTime,bytes32 zoneHash,uint256 salt,bytes32 conduitKey,uint256 counter)ConsiderationItem(uint8 itemType,address token,uint256 identifierOrCriteria,uint256 startAmount,uint256 endAmount,address recipient)OfferItem(uint8 itemType,address token,uint256 identifierOrCriteria,uint256 startAmount,uint256 endAmount)";
const OFFER_ITEM_TYPE: &str =
    "OfferItem(uint8 itemType,address token,uint256 identifierOrCriteria,uint256 startAmount,uint256 endAmount)";
const CONSIDERATION_ITEM_TYPE: &str = "ConsiderationItem(uint8 itemType,address token,uint256 identifierOrCriteria,uint256 startAmount,uint256 endAmount,address recipient)";

static DOMAIN_TYPEHASH: once_cell::sync::Lazy<B256> =
    once_cell::sync::Lazy::new(|| keccak256(DOMAIN_TYPE.as_bytes()));
static ORDER_TYPEHASH: once_cell::sync::Lazy<B256> =
    once_cell::sync::Lazy::new(|| keccak256(ORDER_TYPE.as_bytes()));
static OFFER_ITEM_TYPEHASH: once_cell::sync::Lazy<B256> =
    once_cell::sync::Lazy::new(|| keccak256(OFFER_ITEM_TYPE.as_bytes()));
static CONSIDERATION_ITEM_TYPEHASH: once_cell::sync::Lazy<B256> =
    once_cell::sync::Lazy::new(|| keccak256(CONSIDERATION_ITEM_TYPE.as_bytes()));

fn malformed(msg: impl Into<String>) -> AppError {
    AppError::Invalid(format!("seaport: {}", msg.into()))
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferItem {
    pub item_type: u8,
    pub token: String,
    pub identifier_or_criteria: String,
    pub start_amount: String,
    pub end_amount: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsiderationItem {
    pub item_type: u8,
    pub token: String,
    pub identifier_or_criteria: String,
    pub start_amount: String,
    pub end_amount: String,
    pub recipient: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderComponents {
    pub offerer: String,
    pub zone: String,
    pub offer: Vec<OfferItem>,
    pub consideration: Vec<ConsiderationItem>,
    pub order_type: u8,
    pub start_time: String,
    pub end_time: String,
    pub zone_hash: String,
    pub salt: String,
    pub conduit_key: String,
    pub counter: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeaportDomain {
    pub name: String,
    pub version: String,
    pub chain_id: u64,
    pub verifying_contract: String,
}

#[derive(Clone, Debug)]
pub struct OrderFees {
    pub gross_wei: U256,
    pub fee_wei: U256,
    pub net_wei: U256,
    pub fee_recipients: Vec<String>,
}

fn parse_u256(value: &Value, field: &str) -> AppResult<U256> {
    let parsed = match value {
        Value::String(s) => {
            let t = s.trim();
            if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                U256::from_str_radix(hex, 16).ok()
            } else {
                U256::from_str_radix(t, 10).ok()
            }
        }
        Value::Number(n) => n.as_u64().map(U256::from),
        _ => None,
    };
    parsed.ok_or_else(|| malformed(format!("{field} is not an integer")))
}

fn parse_u8(value: &Value, field: &str) -> AppResult<u8> {
    let n = parse_u256(value, field)?;
    u8::try_from(n).map_err(|_| malformed(format!("{field} is out of range")))
}

fn parse_address(value: &Value, field: &str) -> AppResult<Address> {
    let s = value
        .as_str()
        .ok_or_else(|| malformed(format!("{field} is not an address")))?;
    s.parse::<Address>()
        .map_err(|_| malformed(format!("{field} is not an address")))
}

fn parse_b256(value: &Value, field: &str) -> AppResult<B256> {
    let s = value
        .as_str()
        .ok_or_else(|| malformed(format!("{field} is not bytes32")))?;
    s.parse::<B256>()
        .map_err(|_| malformed(format!("{field} is not bytes32")))
}

fn parse_offer_item(value: &Value, field: &str) -> AppResult<OfferItem> {
    let obj = value
        .as_object()
        .ok_or_else(|| malformed(format!("{field} is not an object")))?;
    Ok(OfferItem {
        item_type: parse_u8(obj.get("itemType").unwrap_or(&Value::Null), "itemType")?,
        token: parse_address(obj.get("token").unwrap_or(&Value::Null), "token")?.to_string(),
        identifier_or_criteria: parse_u256(
            obj.get("identifierOrCriteria").unwrap_or(&Value::Null),
            "identifierOrCriteria",
        )?
        .to_string(),
        start_amount: parse_u256(
            obj.get("startAmount").unwrap_or(&Value::Null),
            "startAmount",
        )?
        .to_string(),
        end_amount: parse_u256(obj.get("endAmount").unwrap_or(&Value::Null), "endAmount")?
            .to_string(),
    })
}

fn parse_consideration_item(value: &Value, field: &str) -> AppResult<ConsiderationItem> {
    let obj = value
        .as_object()
        .ok_or_else(|| malformed(format!("{field} is not an object")))?;
    Ok(ConsiderationItem {
        item_type: parse_u8(obj.get("itemType").unwrap_or(&Value::Null), "itemType")?,
        token: parse_address(obj.get("token").unwrap_or(&Value::Null), "token")?.to_string(),
        identifier_or_criteria: parse_u256(
            obj.get("identifierOrCriteria").unwrap_or(&Value::Null),
            "identifierOrCriteria",
        )?
        .to_string(),
        start_amount: parse_u256(
            obj.get("startAmount").unwrap_or(&Value::Null),
            "startAmount",
        )?
        .to_string(),
        end_amount: parse_u256(obj.get("endAmount").unwrap_or(&Value::Null), "endAmount")?
            .to_string(),
        recipient: parse_address(obj.get("recipient").unwrap_or(&Value::Null), "recipient")?
            .to_string(),
    })
}

pub fn parse_order_components(value: &Value) -> AppResult<OrderComponents> {
    let obj = value
        .as_object()
        .ok_or_else(|| malformed("order components is not an object"))?;
    let offer = obj
        .get("offer")
        .and_then(Value::as_array)
        .ok_or_else(|| malformed("offer is not an array"))?
        .iter()
        .enumerate()
        .map(|(i, v)| parse_offer_item(v, &format!("offer[{i}]")))
        .collect::<AppResult<Vec<_>>>()?;
    let consideration = obj
        .get("consideration")
        .and_then(Value::as_array)
        .ok_or_else(|| malformed("consideration is not an array"))?
        .iter()
        .enumerate()
        .map(|(i, v)| parse_consideration_item(v, &format!("consideration[{i}]")))
        .collect::<AppResult<Vec<_>>>()?;

    Ok(OrderComponents {
        offerer: parse_address(obj.get("offerer").unwrap_or(&Value::Null), "offerer")?.to_string(),
        zone: parse_address(obj.get("zone").unwrap_or(&Value::Null), "zone")?.to_string(),
        offer,
        consideration,
        order_type: parse_u8(obj.get("orderType").unwrap_or(&Value::Null), "orderType")?,
        start_time: parse_u256(obj.get("startTime").unwrap_or(&Value::Null), "startTime")?
            .to_string(),
        end_time: parse_u256(obj.get("endTime").unwrap_or(&Value::Null), "endTime")?.to_string(),
        zone_hash: parse_b256(obj.get("zoneHash").unwrap_or(&Value::Null), "zoneHash")?.to_string(),
        salt: parse_u256(obj.get("salt").unwrap_or(&Value::Null), "salt")?.to_string(),
        conduit_key: parse_b256(obj.get("conduitKey").unwrap_or(&Value::Null), "conduitKey")?
            .to_string(),
        counter: parse_u256(obj.get("counter").unwrap_or(&Value::Null), "counter")?.to_string(),
    })
}

fn parse_domain(value: &Value) -> AppResult<SeaportDomain> {
    let obj = value
        .as_object()
        .ok_or_else(|| malformed("typed-data domain is missing"))?;
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| malformed("domain name is missing"))?;
    let version = obj
        .get("version")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| malformed("domain version is missing"))?;
    let chain = parse_u256(obj.get("chainId").unwrap_or(&Value::Null), "domain chainId")?;
    let chain_id = u64::try_from(chain).map_err(|_| malformed("domain chainId is out of range"))?;
    let verifying = parse_address(
        obj.get("verifyingContract").unwrap_or(&Value::Null),
        "verifyingContract",
    )?;
    Ok(SeaportDomain {
        name: name.to_string(),
        version: version.to_string(),
        chain_id,
        verifying_contract: verifying.to_string(),
    })
}

fn collect_bulk_leaves<'a>(
    node: &'a Value,
    depth: usize,
    out: &mut Vec<&'a Value>,
) -> AppResult<()> {
    if depth > 24 {
        return Err(malformed("bulk order tree exceeds maximum depth"));
    }
    match node {
        Value::Array(items) => {
            for child in items {
                collect_bulk_leaves(child, depth + 1, out)?;
            }
            Ok(())
        }
        Value::Object(_) => {
            if node
                .get("offer")
                .and_then(Value::as_array)
                .map(|a| !a.is_empty())
                .unwrap_or(false)
            {
                out.push(node);
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Parse the `signatureRequest.message` JSON string from `/listings/actions`.
/// Returns the domain plus every non-padding order leaf.
pub fn parse_typed_data(raw: &str) -> AppResult<(SeaportDomain, Vec<OrderComponents>)> {
    let root: Value = serde_json::from_str(raw).map_err(|_| malformed("typed data is not JSON"))?;
    let domain = parse_domain(root.get("domain").unwrap_or(&Value::Null))?;
    let primary = root
        .get("primaryType")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let message = root.get("message").unwrap_or(&Value::Null);

    let leaves = match primary {
        "OrderComponents" => vec![parse_order_components(message)?],
        "BulkOrder" => {
            let tree = message
                .get("tree")
                .or_else(|| message.get("message").and_then(|m| m.get("tree")))
                .filter(|v| v.is_array())
                .ok_or_else(|| malformed("bulk order tree is missing"))?;
            let mut leaf_vals = Vec::new();
            collect_bulk_leaves(tree, 0, &mut leaf_vals)?;
            leaf_vals
                .into_iter()
                .map(parse_order_components)
                .collect::<AppResult<Vec<_>>>()?
        }
        other => {
            return Err(malformed(format!(
                "unsupported signature request type: {other}"
            )))
        }
    };

    if leaves.is_empty() {
        return Err(malformed("typed data contains no orders"));
    }
    Ok((domain, leaves))
}

fn word_u256(value: U256) -> [u8; 32] {
    value.to_be_bytes()
}

fn word_address(value: Address) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[12..].copy_from_slice(value.as_slice());
    out
}

fn word_b256(value: B256) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(value.as_slice());
    out
}

fn word_u8(value: u8) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[31] = value;
    out
}

fn offer_item_hash(item: &OfferItem) -> AppResult<B256> {
    let token = item
        .token
        .parse::<Address>()
        .map_err(|_| malformed("token"))?;
    let mut buf = Vec::with_capacity(32 * 6);
    buf.extend_from_slice(OFFER_ITEM_TYPEHASH.as_slice());
    buf.extend_from_slice(&word_u8(item.item_type));
    buf.extend_from_slice(&word_address(token));
    buf.extend_from_slice(&word_u256(parse_u256(
        &json!(item.identifier_or_criteria),
        "identifierOrCriteria",
    )?));
    buf.extend_from_slice(&word_u256(parse_u256(
        &json!(item.start_amount),
        "startAmount",
    )?));
    buf.extend_from_slice(&word_u256(parse_u256(
        &json!(item.end_amount),
        "endAmount",
    )?));
    Ok(keccak256(buf))
}

fn consideration_item_hash(item: &ConsiderationItem) -> AppResult<B256> {
    let token = item
        .token
        .parse::<Address>()
        .map_err(|_| malformed("token"))?;
    let recipient = item
        .recipient
        .parse::<Address>()
        .map_err(|_| malformed("recipient"))?;
    let mut buf = Vec::with_capacity(32 * 7);
    buf.extend_from_slice(CONSIDERATION_ITEM_TYPEHASH.as_slice());
    buf.extend_from_slice(&word_u8(item.item_type));
    buf.extend_from_slice(&word_address(token));
    buf.extend_from_slice(&word_u256(parse_u256(
        &json!(item.identifier_or_criteria),
        "identifierOrCriteria",
    )?));
    buf.extend_from_slice(&word_u256(parse_u256(
        &json!(item.start_amount),
        "startAmount",
    )?));
    buf.extend_from_slice(&word_u256(parse_u256(
        &json!(item.end_amount),
        "endAmount",
    )?));
    buf.extend_from_slice(&word_address(recipient));
    Ok(keccak256(buf))
}

pub fn order_struct_hash(order: &OrderComponents) -> AppResult<B256> {
    let offerer = order
        .offerer
        .parse::<Address>()
        .map_err(|_| malformed("offerer"))?;
    let zone = order
        .zone
        .parse::<Address>()
        .map_err(|_| malformed("zone"))?;
    let zone_hash = order
        .zone_hash
        .parse::<B256>()
        .map_err(|_| malformed("zoneHash"))?;
    let conduit_key = order
        .conduit_key
        .parse::<B256>()
        .map_err(|_| malformed("conduitKey"))?;

    let mut offer_hashes = Vec::with_capacity(order.offer.len());
    for item in &order.offer {
        offer_hashes.extend_from_slice(offer_item_hash(item)?.as_slice());
    }
    let mut consideration_hashes = Vec::with_capacity(order.consideration.len());
    for item in &order.consideration {
        consideration_hashes.extend_from_slice(consideration_item_hash(item)?.as_slice());
    }

    let mut buf = Vec::with_capacity(32 * 12);
    buf.extend_from_slice(ORDER_TYPEHASH.as_slice());
    buf.extend_from_slice(&word_address(offerer));
    buf.extend_from_slice(&word_address(zone));
    buf.extend_from_slice(keccak256(&offer_hashes).as_slice());
    buf.extend_from_slice(keccak256(&consideration_hashes).as_slice());
    buf.extend_from_slice(&word_u8(order.order_type));
    buf.extend_from_slice(&word_u256(parse_u256(
        &json!(order.start_time),
        "startTime",
    )?));
    buf.extend_from_slice(&word_u256(parse_u256(&json!(order.end_time), "endTime")?));
    buf.extend_from_slice(&word_b256(zone_hash));
    buf.extend_from_slice(&word_u256(parse_u256(&json!(order.salt), "salt")?));
    buf.extend_from_slice(&word_b256(conduit_key));
    buf.extend_from_slice(&word_u256(parse_u256(&json!(order.counter), "counter")?));
    Ok(keccak256(buf))
}

pub fn domain_separator(domain: &SeaportDomain) -> AppResult<B256> {
    let verifying = domain
        .verifying_contract
        .parse::<Address>()
        .map_err(|_| malformed("verifyingContract"))?;
    let mut buf = Vec::with_capacity(32 * 5);
    buf.extend_from_slice(DOMAIN_TYPEHASH.as_slice());
    buf.extend_from_slice(keccak256(domain.name.as_bytes()).as_slice());
    buf.extend_from_slice(keccak256(domain.version.as_bytes()).as_slice());
    buf.extend_from_slice(&word_u256(U256::from(domain.chain_id)));
    buf.extend_from_slice(&word_address(verifying));
    Ok(keccak256(buf))
}

/// EIP-712 signing digest: `keccak256(0x1901 || domainSeparator || structHash)`.
pub fn order_digest(domain: &SeaportDomain, order: &OrderComponents) -> AppResult<B256> {
    let domain_hash = domain_separator(domain)?;
    let struct_hash = order_struct_hash(order)?;
    let mut buf = Vec::with_capacity(66);
    buf.extend_from_slice(&[0x19, 0x01]);
    buf.extend_from_slice(domain_hash.as_slice());
    buf.extend_from_slice(struct_hash.as_slice());
    Ok(keccak256(buf))
}

pub fn sign_order(
    signer: &PrivateKeySigner,
    domain: &SeaportDomain,
    order: &OrderComponents,
) -> AppResult<String> {
    let digest = order_digest(domain, order)?;
    let sig = signer
        .sign_hash_sync(&digest)
        .map_err(|e| AppError::Crypto(format!("seaport sign: {e}")))?;
    Ok(format!("0x{}", hex::encode(sig.as_bytes())))
}

/// The exact JSON body OpenSea expects under `parameters`.
pub fn to_parameters(order: &OrderComponents) -> Value {
    let mut value = serde_json::to_value(order).unwrap_or(Value::Null);
    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "totalOriginalConsiderationItems".into(),
            json!(order.consideration.len()),
        );
    }
    value
}

pub fn order_token(order: &OrderComponents) -> AppResult<(String, String)> {
    let item = order
        .offer
        .first()
        .ok_or_else(|| malformed("order offers no item"))?;
    Ok((
        item.token.to_lowercase(),
        item.identifier_or_criteria.clone(),
    ))
}

pub fn split_consideration(order: &OrderComponents) -> AppResult<OrderFees> {
    let offerer = order
        .offerer
        .parse::<Address>()
        .map_err(|_| malformed("offerer"))?
        .to_string()
        .to_lowercase();
    let mut gross = U256::ZERO;
    let mut fee = U256::ZERO;
    let mut seller = U256::ZERO;
    let mut recipients: Vec<String> = Vec::new();

    for item in &order.consideration {
        let amount = parse_u256(&json!(item.start_amount), "startAmount")?;
        gross = gross
            .checked_add(amount)
            .ok_or_else(|| malformed("consideration gross amount overflow"))?;
        let recipient = item
            .recipient
            .parse::<Address>()
            .map_err(|_| malformed("recipient"))?
            .to_string()
            .to_lowercase();
        if recipient == offerer {
            seller = seller
                .checked_add(amount)
                .ok_or_else(|| malformed("seller payout amount overflow"))?;
            continue;
        }
        fee = fee
            .checked_add(amount)
            .ok_or_else(|| malformed("consideration fee amount overflow"))?;
        if !recipients.iter().any(|r| r.to_lowercase() == recipient) {
            recipients.push(item.recipient.clone());
        }
    }

    if seller.is_zero() {
        return Err(malformed(
            "order has no positive consideration payout to the seller",
        ));
    }

    Ok(OrderFees {
        gross_wei: gross,
        fee_wei: fee,
        net_wei: seller,
        fee_recipients: recipients,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_typed_data() -> &'static str {
        r#"{
          "primaryType": "OrderComponents",
          "domain": {
            "name": "Seaport",
            "version": "1.6",
            "chainId": 8453,
            "verifyingContract": "0x0000000000000068F116a894984e2DB1123eB395"
          },
          "message": {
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
            "salt": "123456789",
            "conduitKey": "0x0000007b02230091a7ed01230072f7006a004d60a8d4e71d599b8104250f0000",
            "counter": "0"
          }
        }"#
    }

    #[test]
    fn parses_single_order() {
        let (domain, leaves) = parse_typed_data(sample_typed_data()).unwrap();
        assert_eq!(domain.chain_id, 8453);
        assert_eq!(leaves.len(), 1);
        assert_eq!(leaves[0].offer[0].identifier_or_criteria, "42");
        assert_eq!(
            leaves[0].consideration[0].start_amount,
            "1000000000000000000"
        );
    }

    #[test]
    fn parses_bulk_order_leaves_and_skips_padding() {
        let base: Value = serde_json::from_str(sample_typed_data()).unwrap();
        let leaf = base["message"].clone();
        let domain = base["domain"].clone();
        let flat = json!({
            "primaryType": "BulkOrder",
            "domain": domain,
            "message": { "tree": [leaf.clone(), { "offer": [] }] }
        });
        let (_, leaves) = parse_typed_data(&flat.to_string()).unwrap();
        assert_eq!(leaves.len(), 1);
        assert_eq!(leaves[0].offer[0].identifier_or_criteria, "42");

        let nested = json!({
            "primaryType": "BulkOrder",
            "domain": base["domain"].clone(),
            "message": { "message": { "tree": [leaf] } }
        });
        let (_, leaves) = parse_typed_data(&nested.to_string()).unwrap();
        assert_eq!(leaves.len(), 1);
        assert_eq!(leaves[0].offer[0].identifier_or_criteria, "42");
    }

    #[test]
    fn rejects_unknown_primary_type() {
        let raw = sample_typed_data().replace("OrderComponents", "SomethingElse");
        assert!(parse_typed_data(&raw).is_err());
    }

    #[test]
    fn splits_seller_and_fee() {
        let (_, leaves) = parse_typed_data(sample_typed_data()).unwrap();
        let fees = split_consideration(&leaves[0]).unwrap();
        assert_eq!(fees.gross_wei, U256::from(1_000_000_000_000_000_000u64));
        assert_eq!(fees.fee_wei, U256::ZERO);
        assert_eq!(fees.net_wei, fees.gross_wei);
    }

    #[test]
    fn parameters_carry_total_consideration_count() {
        let (_, leaves) = parse_typed_data(sample_typed_data()).unwrap();
        let params = to_parameters(&leaves[0]);
        assert_eq!(params["totalOriginalConsiderationItems"], 1);
        assert_eq!(params["offer"][0]["itemType"], 2);
        assert_eq!(params["offer"][0]["identifierOrCriteria"], "42");
    }

    #[test]
    fn digest_is_stable() {
        // Cross-checked against viem's hashTypedData for this fixture.
        let (domain, leaves) = parse_typed_data(sample_typed_data()).unwrap();
        let digest = order_digest(&domain, &leaves[0]).unwrap();
        assert_eq!(
            digest.to_string(),
            "0x97e80ea2f9c37bd5d71ba11e693accd8fd88769c24b778f2efdc68ea6db77fda"
        );
    }

    #[test]
    fn signature_matches_viem() {
        // Fixture rewritten with the Hardhat account #0 as offerer/recipient;
        // expected signature produced by viem's signTypedData (electrum v = 27/28).
        let raw = sample_typed_data().replace(
            "0x1111111111111111111111111111111111111111",
            "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266",
        );
        let (domain, leaves) = parse_typed_data(&raw).unwrap();
        let key = hex::decode("ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80")
            .unwrap();
        let signer = PrivateKeySigner::from_bytes(&B256::from_slice(&key)).unwrap();
        let signature = sign_order(&signer, &domain, &leaves[0]).unwrap();
        assert_eq!(
            signature,
            "0x9ce863b0ea68264b94f71773fae551433cfecfb87dd1129fb834af5c38983ec862eb576ef65588d9a49427268e957b6d7b3c35810fef69184ca1a72b7f3bd9ee1c"
        );
    }

    #[test]
    fn parses_nested_bulk_order_tree_for_three_items() {
        let single: Value = serde_json::from_str(sample_typed_data()).unwrap();
        let mut o1 = single["message"].clone();
        let mut o2 = single["message"].clone();
        let mut o3 = single["message"].clone();
        o1["offer"][0]["identifierOrCriteria"] = json!("1");
        o2["offer"][0]["identifierOrCriteria"] = json!("2");
        o3["offer"][0]["identifierOrCriteria"] = json!("3");
        let pad = json!({
            "offerer": "0x0000000000000000000000000000000000000000",
            "offer": []
        });
        let bulk = json!({
            "primaryType": "BulkOrder",
            "domain": single["domain"],
            "message": {
                "tree": [[o1, o2], [o3, pad]]
            }
        });
        let (_, leaves) = parse_typed_data(&serde_json::to_string(&bulk).unwrap()).unwrap();
        assert_eq!(leaves.len(), 3);
        let ids: Vec<&str> = leaves
            .iter()
            .map(|l| l.offer[0].identifier_or_criteria.as_str())
            .collect();
        assert_eq!(ids, vec!["1", "2", "3"]);
    }

    #[test]
    fn rejects_zero_seller_payout_consideration() {
        let (_, mut leaves) = parse_typed_data(sample_typed_data()).unwrap();
        let leaf = &mut leaves[0];
        leaf.consideration[0].start_amount = "0".into();
        leaf.consideration[0].end_amount = "0".into();
        leaf.consideration.push(ConsiderationItem {
            item_type: 0,
            token: "0x0000000000000000000000000000000000000000".into(),
            identifier_or_criteria: "0".into(),
            start_amount: "1000000000000000000".into(),
            end_amount: "1000000000000000000".into(),
            recipient: "0x9999999999999999999999999999999999999999".into(),
        });
        assert!(split_consideration(leaf).is_err());
    }
}
