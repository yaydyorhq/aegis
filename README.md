# Aegis

Dark Web3 / EVM command center — Tauri 2 + React + TypeScript + Tailwind + SQLite.

Local encrypted wallet vault (Argon2id + AES-256-GCM), multi-wallet fleet, mint queue, NFT scanner, OpenSea eligibility checks, collection PnL, and multi-chain RPC — all keys and data stay on your device.

![Dashboard](screenshots/dashboard.png)

## Features

### Dashboard

At-a-glance portfolio performance panel fed by real scans: net PnL (ETH), ROI %, latest collection scan (floor source, price, wallet/chain coverage), net flow across wallets, and last-updated time — plus chain activity shortcuts.

![Dashboard portfolio performance](screenshots/dashboard.png)

### Wallets

Local encrypted vault — generate, import, and bulk-create wallets, organize them into groups (Burner / Main), copy addresses, and edit labels. Keys never leave the device.

- **Manage Funds**: transfer / deposit / withdraw between chains and contracts from one modal.

![Wallets](screenshots/wallets.png)

![Manage Funds modal](screenshots/funds-modal.png)

### Minting

Queue of mint tasks signed and broadcast from the local vault. Track per-task gas mode (auto / gas limit), value, chain, and live status (Simulated / Minted with tx link / Failed), then run the whole queue.

- **Create Task** (modal): SeaDrop public drop / OpenSea stage helpers, contract + chain, function selector with raw HEX mode, parameters, value, GTD / allowlist proof-or-signature filter, and multi-wallet selection.

![Minting queue](screenshots/minting.png)

![Create Task modal](screenshots/minting-modal.png)

### Eligible Check

Check drop eligibility across the whole wallet fleet at once: OpenSea stages (FCFS / presale via SIWE) first, then SeaDrop public drop or holdings. Filter by group, pick wallets, point at a collection contract, and review a persistent history of results.

![Eligible Check](screenshots/eligible.png)

### NFT Checker & Gallery (ERC-721 / ERC-1155 + OpenRarity)

- **NFT Checker** — scan ERC-721 holdings per wallet + chain via `Transfer` log queries with adaptive block ranges (**Window `0` = full history from genesis**), or sync **ERC-721 & ERC-1155** holdings + quantities + **OpenRarity** ranks directly from OpenSea (`nft_sync_opensea`).
- **Gallery** — cached NFT portfolio with OpenRarity rank & tier badges (`Legendary` ≤1%, `Epic` ≤10%, `Rare` ≤33%, `Common` >33%), rarity tier filters, Rarest/Commonest sorting, ERC-1155 balance badges (`ERC-1155 ×N`), and one-click OpenRarity enrichment (`nft_enrich_rarity`).

![NFT Checker](screenshots/nft-checker.png)

![Gallery](screenshots/gallery.png)

### Transfer, Bulk Sell, Instant Sell & Swap

- **Transfer (`/transfer`)** — queue **ERC-721** (`0x42842e0e`) and **ERC-1155** (`0xf242432a`) `safeTransferFrom` transactions across wallets using the durable task engine (`kind = "transfer"`), with automatic ERC-165 token standard detection, per-item quantity inputs, nonce allocation, and receipt polling.
- **Bulk Sell (`/bulk-sell`)** — prepare and sign OpenSea Seaport 1.6 listings for cached NFTs. Verifies order economics (offerer, asset, price, fees, and duration) before EIP-712 signing, and queues required `setApprovalForAll` transactions (`kind = "approval"`).
- **Instant Sell (`/instant-sell`)** — dump held NFTs into live OpenSea collection offers (`fulfillAdvancedOrder` `0xe7acab24`). Fetches and sorts active collection offers into a best-bid execution ladder, enforces a minimum floor guard, resolves Seaport conduit operators (`conduitController` → `getConduit`), and broadcasts fulfillment transactions (`kind = "instant_sell"`).
- **Swap (`/swap`)** — multi-wallet token swaps and 1:1 native wrap/unwrap (`ETH ⇄ WETH`, `BNB ⇄ WBNB`) powered by **Relay Protocol (`https://api.relay.link/quote/v2`)** with direct WETH9 `deposit()` / `withdraw(uint256)` fallback. Supports curated + custom ERC-20 tokens, Fixed and Max-balance modes, configurable slippage, and live execution queue (`kind = "swap"`).

### PnL (Collection, Shareable PnL Card, Monthly, Lifetime & Wallet Flow)

Five views under `/pnl`:

- **Collection PnL** — Tracecard-style mint/buy/sell accounting for one collection across selected wallets, priced from Seaport orders and tx value, with OpenSea floor pricing, live ETH/USDT conversion (`eth_usdt_quote`), and configurable fee %. Window `0` = full history.
- **PnL Card** — shareable **Landscape (`959×600`)** and **Portrait (`600×959`)** PnL card generator with custom background image upload, drag-to-pan, zoom & dark vignette controls, live ETH/USD metrics, and instant 2× retina **PNG export**.
- **Monthly PnL** — calendar month navigator (`YYYY-MM`), daily net PnL activity calendar grid with day filtering, monthly summary metrics, and scan history management.
- **Lifetime PnL** — all-time portfolio leaderboard aggregating the latest snapshot per collection across all stored scans (Net PnL, Realized, Unrealized, Capital Deployed, and Held/Sold counts).
- **Wallet Flow** — per-wallet native & ERC-20 net flow over a block window with persisted scan history.

Feeds the Dashboard's portfolio performance panel.

![Collection PnL](screenshots/pnl.png)

### Activity

Append-only local ledger of every operation — wallet, mint, eligibility, NFT, vault, chain, PnL, API key, and RPC events with time and status, filterable by kind.

![Activity](screenshots/activity.png)

### Chains & RPC / API Settings / Settings

Manage custom chains and RPC endpoints, third-party API keys (e.g. OpenSea), and app preferences.

## Develop

```bash
npm install
npm run tauri dev
```

## Build

```bash
npm run tauri build
```

Installers land in `src-tauri/target/release/bundle/`.

## Stack

- Frontend: React 19, Vite, Tailwind v4, zustand
- Backend: Tauri 2 (Rust), rusqlite, alloy, argon2, aes-gcm
- Secrets never leave the device
