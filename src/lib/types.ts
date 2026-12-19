export interface WalletRow {
  id: number;
  label: string;
  address: string;
  created_at: number;
  group_id: number | null;
}

export interface WalletGroup {
  id: number;
  name: string;
  created_at: number;
  wallet_count: number;
}

export interface BulkImportItem {
  label?: string | null;
  private_key: string;
}

export interface BulkImportResultItem {
  index: number;
  status: "imported" | "duplicate" | "invalid";
  address: string | null;
  label: string | null;
  error: string | null;
}

export interface ChainRow {
  id: number;
  name: string;
  chain_id: number;
  rpc_url: string;
  symbol: string;
  explorer: string | null;
  enabled: number;
}

export interface ActivityRow {
  id: number;
  kind: string;
  summary: string;
  payload: string | null;
  ok: number;
  created_at: number;
}

export interface MintTaskRow {
  id: number;
  chain_id: number;
  contract: string;
  quantity: number;
  value_wei: string | null;
  calldata?: string | null;
  status: string;
  tx_hash: string | null;
  error: string | null;
  wallet_id?: number | null;
  created_at: number;
  updated_at: number;
  function_name?: string | null;
  is_hex?: boolean;
  parameters?: string | null;
  rpc_endpoints?: string | null;
  flashbots?: boolean;
  gas_limit?: string | null;
  max_fee_gwei?: string | null;
  priority_fee_gwei?: string | null;
  nonce_override?: string | null;
  scheduled_at?: number | null;
  delay_ms?: number;
  mode?: string;
  poll_attempts?: number;
  prev_tx_hash?: string | null;
  bump_count?: number;
  retry_until?: number | null;
  kind?: string;
}

export interface EligibilityRow {
  id: number;
  wallet_id: number | null;
  wallet_address?: string;
  collection: string;
  result: number;
  detail: string | null;
  checked_at: number;
}

export interface NftItem {
  id: number;
  wallet_id: number | null;
  chain_id: number;
  contract: string;
  token_id: string;
  uri: string | null;
  image?: string | null;
  name?: string | null;
  opensea_url?: string | null;
  standard?: string;
  quantity?: number;
  rarity_rank?: number | null;
  rarity_max?: number | null;
  collection_slug?: string | null;
  fetched_at: number;
}

export interface ListingCurrency {
  address: string;
  symbol: string;
  decimals: number;
}

export interface CollectionFee {
  percent: number;
  required: boolean;
}

export interface CollectionListingInfo {
  slug: string;
  name: string;
  chain: string;
  contract: string;
  currency: ListingCurrency;
  fees: CollectionFee[];
}

export interface PlannedApproval {
  wallet_id: number;
  address: string;
  label: string;
  chain_id: number;
  from: string;
  to: string;
  data: string;
  value: string;
  contract: string;
  token_id: string;
}

export interface PlannedOrder {
  wallet_id: number;
  address: string;
  label: string;
  chain_id: number;
  chain: string;
  contract: string;
  token_id: string;
  protocol_address: string;
  price_wei: string;
  fee_wei: string;
  net_wei: string;
  price_display: string;
  fee_display: string;
  net_display: string;
  fee_recipients: string[];
  end_time: number;
}

export interface PlannedWallet {
  wallet_id: number;
  address: string;
  label: string;
  chain_id: number;
  approvals: PlannedApproval[];
  orders: PlannedOrder[];
}

export interface ListingPlan {
  collection: CollectionListingInfo;
  price_wei: string;
  price_display: string;
  duration_days: number;
  end_time: number;
  wallets: PlannedWallet[];
}

export interface ListingSubmitResult {
  wallet_id: number;
  address: string;
  contract: string;
  token_id: string;
  order_hash: string | null;
  error: string | null;
}

export interface VaultStatus {
  initialized: boolean;
  unlocked: boolean;
}

export interface RpcTestResult {
  ok: boolean;
  chain_id_returned: number | null;
  block_number?: number | null;
  latency_ms: number | null;
  error: string | null;
  /** Whether this endpoint supports eth_call (contract interaction). */
  eth_call_ok?: boolean | null;
}

export interface CredentialProbeResult {
  id: number;
  provider: string;
  ok: boolean;
  latency_ms: number;
  detail: string | null;
  warning: string | null;
  error: string | null;
}

export interface PublicDrop {
  mint_price_wei: string;
  start_time: number;
  end_time: number;
  max_per_wallet: number;
  fee_bps: number;
  restrict_fee_recipients: boolean;
}

export interface SeaDropPlan {
  to: string;
  nft_contract: string;
  fee_recipient: string;
  fee_source: string;
  calldata: string;
  value_wei: string;
  value_eth: string;
  quantity: number;
  drop: PublicDrop;
  live: boolean;
  /** Minted count read from the proxy (null when unreadable). */
  total_supply?: number | null;
  /** Collection cap (null when unset / unlimited). */
  max_supply?: number | null;
  /** max_supply - total_supply when both are known. */
  remaining?: number | null;
}

export interface OpenSeaMintPlan {
  to: string;
  calldata: string;
  value_wei: string;
  value_eth: string;
  quantity: number;
  stage_type: string;
  stage_index: number;
  slug: string;
  network_id: number;
  nft_contract: string;
}

export interface AllowlistEntryInfo {
  address: string;
  has_proof: boolean;
  has_signature: boolean;
  has_calldata: boolean;
}

export interface AllowlistMatchRow {
  wallet_id: number;
  address: string;
  matched: boolean;
  has_proof: boolean;
  has_signature: boolean;
  has_calldata: boolean;
}

export interface SkippedWallet {
  wallet_id: number;
  address: string;
  reason: string;
}

export interface EnqueueBatchResult {
  tasks: MintTaskRow[];
  skipped: SkippedWallet[];
}

export interface MintOpenSeaEnqueueArgs {
  wallet_ids: number[];
  chain_id: number;
  collection: string;
  quantity: number;
  token_id?: string | null;
  rpc_endpoints?: string[] | null;
  flashbots?: boolean;
  gas_limit?: string | null;
  max_fee_gwei?: string | null;
  priority_fee_gwei?: string | null;
  scheduled_at?: number | null;
  delay_ms?: number | null;
  mode?: string | null;
  /** War window deadline (unix ms); defaults to scheduled_at + 5 min for execute. */
  retry_until?: number | null;
}

export interface PortfolioCollectionSummary {
  contract: string;
  chain_id: number;
  native_symbol: string;
  net_eth: string | null;
  roi_pct: number | null;
  spent_eth: string;
  gas_eth: string;
  holding: number;
  balance: number;
  floor_eth: string | null;
  floor_source: string | null;
  scanned_at: number;
  wallets: number;
}

export interface PortfolioStats {
  wallets: number;
  pairs: number;
  net_flow_eth: string | null;
  latest_at: number | null;
  collection: PortfolioCollectionSummary | null;
}

export interface StatsOverview {
  wallets: number;
  tasks: number;
  rpc_endpoints: number;
  eligible_checks: number;
  activity_records: number;
  vault_unlocked: boolean;
  api_providers: number;
  portfolio: PortfolioStats;
}

export interface ModuleStatusItem {
  label: string;
  status: string;
  detail: string;
  ok: boolean;
}

// ── Manage Funds (disperse / consolidate) ──────────────────────────

export interface FundsStartArgs {
  mode: "disperse" | "consolidate";
  amount_mode: "fixed" | "target";
  asset: string;
  chain_id: number;
  amount_wei: string;
  anchor_wallet_id: number;
  peer_wallet_ids: number[];
}

export interface FundJobRow {
  id: number;
  mode: string;
  amount_mode: string;
  asset: string;
  chain_id: number;
  amount_wei: string;
  anchor_wallet_id: number;
  peer_wallet_ids: number[];
  status: string;
  total_count: number;
  success_count: number;
  failed_count: number;
  created_at: number;
  updated_at: number;
}

export interface FundTxRow {
  id: number;
  job_id: number;
  seq: number;
  kind: string;
  wallet_id: number;
  from_address: string;
  to_address: string;
  amount_wei: string;
  status: string;
  tx_hash: string | null;
  error: string | null;
  created_at: number;
  updated_at: number;
}

export interface FundPreviewRow {
  wallet_id: number;
  from_address: string;
  to_address: string;
  balance_wei: string;
  send_wei: string;
  skip_reason: string | null;
}

export interface FundPreview {
  rows: FundPreviewRow[];
  total_send_wei: string;
  is_native: boolean;
  decimals: number;
  symbol: string;
  warnings: string[];
}

// ── PnL ─────────────────────────────────────────────────────────────

export interface PnlToken {
  contract: string;
  symbol: string;
  decimals: number;
  balance: string;
  net_flow: string;
}

export interface PnlResult {
  wallet_id: number;
  chain_id: number;
  status: string;
  source: string;
  native_symbol: string;
  native_balance: string;
  net_native_flow: string | null;
  tokens: PnlToken[];
  unrealized_eth: string;
  realized_eth: string;
  note: string | null;
  scanned_at: number;
  window_blocks: number;
  from_block: number;
  to_block: number;
}

export interface PnlHistoryRow {
  id: number;
  wallet_id: number;
  chain_id: number;
  status: string;
  scanned_at: number;
  summary: {
    source?: string;
    native_symbol?: string;
    native_balance?: string;
    net_native_flow?: string | null;
    token_count?: number;
    window_blocks?: number;
    from_block?: number;
    to_block?: number;
  } | null;
}

// ── Collection PnL ───────────────────────────────────────────────

export interface CollectionPnlRow {
  wallet_id: number | null;
  label: string;
  address: string;
  minted: number;
  bought: number;
  sold: number;
  holding: number;
  balance: number;
  balance_known: boolean;
  out_of_window: number;
  spent_eth: string;
  gas_eth: string;
  realized_eth: string;
  unrealized_eth: string | null;
  net_eth: string | null;
  roi_pct: number | null;
  basis_incomplete: boolean;
  unpriced_sales: number;
  transfer_in: number;
  transfer_out: number;
}

export interface CollectionPnlTotals {
  wallets: number;
  minted: number;
  bought: number;
  sold: number;
  holding: number;
  balance: number;
  spent_eth: string;
  gas_eth: string;
  realized_eth: string;
  unrealized_eth: string | null;
  net_eth: string | null;
  roi_pct: number | null;
  basis_incomplete: boolean;
  unpriced_sales: number;
}

export interface CollectionPnlResult {
  contract: string;
  chain_id: number;
  native_symbol: string;
  window_blocks: number;
  from_block: number;
  to_block: number;
  floor_eth: string | null;
  floor_source: string | null;
  fee_bps: number;
  rows: CollectionPnlRow[];
  totals: CollectionPnlTotals;
  warnings: string[];
  scanned_at: number;
}

/** One point of the dashboard net-worth sparkline (a past Collection PnL scan). */
export interface CollectionPnlPoint {
  native_symbol: string;
  scanned_at: number;
  net_eth: string | null;
  roi_pct: number | null;
}

/** Live native balance for one wallet on one chain (~20s dashboard poll). */
export interface LiveWalletBalance {
  wallet_id: number;
  /** ETH decimal string; null when the RPC failed for this wallet. */
  balance_eth: string | null;
}

export interface LiveChainBalance {
  chain_id: number;
  chain_name: string;
  native_symbol: string;
  total_eth: string;
  failed: number;
  /** One entry per vault wallet, richest first. */
  balances: LiveWalletBalance[];
}

export interface PortfolioLive {
  /** Every enabled chain, same order as chain_list. */
  chains: LiveChainBalance[];
  fetched_at: number;
}

/** Per-chain gas price + endpoint health (Dashboard Network board, ~60s poll). */
export interface ChainNetworkStatus {
  chain_id: number;
  chain_name: string;
  symbol: string;
  gas_gwei: number | null;
  endpoints_total: number;
  endpoints_ok: number;
  best_latency_ms: number | null;
}

export interface NetworkOverview {
  chains: ChainNetworkStatus[];
  fetched_at: number;
}

/** Per-stage eligibility cell for one wallet. */
export interface StageMatrixCell {
  stage_name: string;
  eligible: boolean;
  max_quantity: number | null;
  price_usd: number | null;
  /** Stage open time (unix ms) when OpenSea reports it. */
  starts_at_ms: number | null;
  /** "live" | "not_started" | "ended" | "unknown" */
  live_status: string;
  /** Human hint: "Live now" / "Opens Sep 28 12:00 UTC" / "Ended Sep 28 12:00 UTC" / "—" */
  schedule_hint: string;
  /** eligible AND live — only actionable cells can be queued. */
  actionable: boolean;
}

/** One wallet row in the eligibility matrix. */
export interface StageMatrixRow {
  wallet_id: number | null;
  address: string;
  collection: string;
  slug: string;
  stages: StageMatrixCell[];
  error: string | null;
  checked_at: number;
}

/** Full matrix result from eligibility_matrix_run. */
export interface StageMatrixResult {
  slug: string;
  collection: string;
  stage_names: string[];
  rows: StageMatrixRow[];
  checked_at: number;
}

// ── Instant Sell ─────────────────────────────────────────────────

export interface CollectionOffer {
  order_hash: string;
  chain: string;
  protocol_address: string;
  offerer: string;
  conduit_key: string;
  salt: string;
  start_time: number;
  end_time: number;
  remaining_quantity: number;
  currency: string;
  currency_symbol: string;
  currency_decimals: number;
  nft_contract: string;
  gross_wei: string;
  fee_wei: string;
  net_wei: string;
  gross_display: string;
  fee_display: string;
  net_display: string;
}

export interface PlannedInstantSale {
  item_id: number;
  wallet_id: number;
  address: string;
  label: string;
  chain_id: number;
  chain: string;
  contract: string;
  token_id: string;
  offer_hash: string;
  protocol_address: string;
  offerer: string;
  conduit_key: string;
  fulfiller_conduit_key: string;
  salt: string;
  currency: string;
  currency_symbol: string;
  currency_decimals: number;
  gross_wei: string;
  fee_wei: string;
  net_wei: string;
  gross_display: string;
  fee_display: string;
  net_display: string;
  end_time: number;
}

export interface SkippedInstantSale {
  item_id: number;
  wallet_id: number;
  address: string;
  token_id: string;
  reason: string;
}

export interface InstantSellPlan {
  collection: CollectionListingInfo;
  min_price_wei: string;
  min_price_display: string;
  total_gross_wei: string;
  total_fee_wei: string;
  total_net_wei: string;
  total_gross_display: string;
  total_fee_display: string;
  total_net_display: string;
  offers: CollectionOffer[];
  sales: PlannedInstantSale[];
  skipped: SkippedInstantSale[];
  approvals: PlannedApproval[];
}

export interface InstantSellItemResult {
  item_id: number;
  wallet_id: number;
  address: string;
  token_id: string;
  offer_hash: string;
  net_display: string;
  ok: boolean;
  task_id: number | null;
  error: string | null;
}

export interface InstantSellSubmitResult {
  queued: number;
  failed: number;
  results: InstantSellItemResult[];
  tasks: MintTaskRow[];
}

// ── Swap ─────────────────────────────────────────────────────────

export interface SwapAsset {
  chain_id: number;
  symbol: string;
  name: string;
  address: string;
  decimals: number;
  is_native: boolean;
  is_wrapped_native: boolean;
}

export interface WalletTokenBalance {
  wallet_id: number;
  address: string;
  label: string;
  balance_wei: string;
  balance_display: string;
  native_wei: string;
  native_display: string;
}

export interface SwapStepTx {
  step_id: string;
  request_id: string | null;
  from: string;
  to: string;
  data: string;
  value: string;
  chain_id: number;
  gas_limit: string | null;
  max_fee_per_gas: string | null;
  max_priority_fee_per_gas: string | null;
}

export interface SwapQuoteResult {
  operation: string;
  request_id: string | null;
  origin_chain_id: number;
  destination_chain_id: number;
  token_in: SwapAsset;
  token_out: SwapAsset;
  amount_in_wei: string;
  amount_in_display: string;
  amount_out_wei: string;
  amount_out_display: string;
  min_amount_out_wei: string;
  min_amount_out_display: string;
  rate: string | null;
  price_impact_pct: string | null;
  gas_fee_usd: string | null;
  relayer_fee_usd: string | null;
  steps: SwapStepTx[];
}

export interface SwapWalletRunResult {
  wallet_id: number;
  address: string;
  label: string;
  operation: string;
  amount_in_display: string;
  amount_out_display: string;
  request_id: string | null;
  ok: boolean;
  task_ids: number[];
  error: string | null;
}

export interface SwapBatchResult {
  queued_wallets: number;
  failed_wallets: number;
  results: SwapWalletRunResult[];
  tasks: MintTaskRow[];
}

export interface RelayIntentStatus {
  request_id: string;
  status: string;
  details: string | null;
  tx_hashes: string[];
}

// ── PnL Records & ETH/USDT Quote ─────────────────────────────────

export interface CollectionPnlRecordRow {
  id: number;
  contract: string;
  chain_id: number;
  scanned_at: number;
  result: CollectionPnlResult;
}

export interface EthUsdtQuote {
  price: number;
  updated_at: string;
  source: string;
  fetched_at_ms: number;
}
