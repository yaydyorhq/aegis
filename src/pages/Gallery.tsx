import { useCallback, useEffect, useMemo, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  ExternalLink,
  LayoutGrid,
  List,
  Loader2,
  RefreshCw,
  Search,
  Sparkles,
} from "lucide-react";
import { ipc } from "../lib/ipc";
import type { ChainRow, NftItem } from "../lib/types";
import { EmptyState, PageHeader, pushToast } from "../components/ui";
import { cn, shortAddress } from "../lib/utils";
import {
  filterWalletsByGroup,
  groupNameMap,
  useWalletStore,
} from "../store/app";

type GroupFilter = number | "all" | "ungrouped";
type RarityTier = "legendary" | "epic" | "rare" | "common";
type TierFilter = "all" | RarityTier | "unranked";
type SortMode = "recent" | "rarest" | "commonest" | "token_id";
type ViewMode = "grid" | "table";

export function rarityTierInfo(
  rank?: number | null,
  maxRank?: number | null,
): { tier: RarityTier; label: string; pctLabel: string; className: string } | null {
  if (!rank || rank <= 0) return null;
  if (!maxRank || maxRank <= 0) {
    return {
      tier: "common",
      label: `#${rank}`,
      pctLabel: "",
      className: "border-line bg-bg/90 text-fg",
    };
  }
  const pct = (rank / maxRank) * 100;
  const pctStr = pct < 1 ? `${pct.toFixed(2)}%` : `${Math.round(pct)}%`;
  if (pct <= 1) {
    return {
      tier: "legendary",
      label: `Legendary #${rank}`,
      pctLabel: `Top ${pctStr}`,
      className: "border-amber-400/50 bg-amber-500/20 text-amber-300",
    };
  }
  if (pct <= 10) {
    return {
      tier: "epic",
      label: `Epic #${rank}`,
      pctLabel: `Top ${pctStr}`,
      className: "border-purple-400/50 bg-purple-500/20 text-purple-300",
    };
  }
  if (pct <= 33) {
    return {
      tier: "rare",
      label: `Rare #${rank}`,
      pctLabel: `Top ${pctStr}`,
      className: "border-sky-400/50 bg-sky-500/20 text-sky-300",
    };
  }
  return {
    tier: "common",
    label: `Common #${rank}`,
    pctLabel: `Top ${pctStr}`,
    className: "border-line bg-bg/85 text-muted",
  };
}

function ageLabel(ts: number): string {
  const mins = Math.floor((Date.now() - ts) / 60_000);
  if (mins < 1) return "just now";
  if (mins < 60) return `${mins}m ago`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h ago`;
  return `${Math.floor(hours / 24)}d ago`;
}

export function GalleryPage() {
  const { wallets, groups, load: loadWallets } = useWalletStore();
  const [items, setItems] = useState<NftItem[]>([]);
  const [chains, setChains] = useState<ChainRow[]>([]);
  const [err, setErr] = useState<string | null>(null);
  const [walletId, setWalletId] = useState("");
  const [walletGroupFilter, setWalletGroupFilter] = useState<GroupFilter>("all");
  const [chainFilter, setChainFilter] = useState("");
  const [tierFilter, setTierFilter] = useState<TierFilter>("all");
  const [sortMode, setSortMode] = useState<SortMode>("recent");
  const [viewMode, setViewMode] = useState<ViewMode>("grid");
  const [query, setQuery] = useState("");
  const [enriching, setEnriching] = useState(false);
  /** Image URLs that failed to load — fall back to the "no image" placeholder
   *  instead of the browser's broken-image icon with raw alt text. */
  const [broken, setBroken] = useState<Set<string>>(new Set());

  const groupNames = useMemo(() => groupNameMap(groups), [groups]);
  const formWallets = useMemo(
    () => filterWalletsByGroup(wallets, walletGroupFilter),
    [wallets, walletGroupFilter],
  );
  const formWalletIds = useMemo(
    () => new Set(formWallets.map((w) => w.id)),
    [formWallets],
  );

  useEffect(() => {
    if (walletId && !formWalletIds.has(Number(walletId))) {
      setWalletId("");
    }
  }, [walletId, formWalletIds]);
  const walletMap = useMemo(() => {
    const m = new Map<number, (typeof wallets)[number]>();
    for (const w of wallets) m.set(w.id, w);
    return m;
  }, [wallets]);
  const chainMap = useMemo(() => {
    const m = new Map<number, ChainRow>();
    for (const c of chains) m.set(c.chain_id, c);
    return m;
  }, [chains]);

  const load = useCallback(async () => {
    try {
      const c = await ipc<ChainRow[]>("chain_list");
      setChains(c);
      await loadWallets();
      const id = walletId ? Number(walletId) : null;
      setItems(await ipc<NftItem[]>("gallery_list", { walletId: id }));
    } catch (e) {
      setErr(String(e));
    }
  }, [loadWallets, walletId]);

  useEffect(() => {
    void load();
  }, [load]);

  const chainsWithItems = useMemo(() => {
    const ids = new Set(items.map((n) => n.chain_id));
    return chains.filter((c) => ids.has(c.chain_id));
  }, [items, chains]);

  // Pre-tier base filter (used to compute live tier counts)
  const baseFiltered = useMemo(() => {
    let out = items;
    if (walletId) {
      const id = Number(walletId);
      out = out.filter((n) => n.wallet_id == null || n.wallet_id === id);
    } else if (walletGroupFilter !== "all") {
      out = out.filter((n) => n.wallet_id != null && formWalletIds.has(n.wallet_id));
    }
    if (chainFilter) {
      const cid = Number(chainFilter);
      out = out.filter((n) => n.chain_id === cid);
    }
    const q = query.trim().toLowerCase();
    if (q) {
      out = out.filter(
        (n) =>
          (n.name || "").toLowerCase().includes(q) ||
          n.token_id.toLowerCase().includes(q) ||
          n.contract.toLowerCase().includes(q) ||
          (n.collection_slug || "").toLowerCase().includes(q),
      );
    }
    return out;
  }, [items, walletId, walletGroupFilter, formWalletIds, chainFilter, query]);

  const tierCounts = useMemo(() => {
    const counts: Record<TierFilter, number> = {
      all: baseFiltered.length,
      legendary: 0,
      epic: 0,
      rare: 0,
      common: 0,
      unranked: 0,
    };
    for (const n of baseFiltered) {
      const info = rarityTierInfo(n.rarity_rank, n.rarity_max);
      if (!info) counts.unranked += 1;
      else counts[info.tier] += 1;
    }
    return counts;
  }, [baseFiltered]);

  const portfolioStats = useMemo(() => {
    let totalUnits = 0;
    let bestRank: number | null = null;
    let bestTierLabel = "No ranked tokens";
    let rankedCount = 0;
    let erc1155Units = 0;
    const contracts = new Set<string>();
    const holdingWallets = new Set<number>();

    for (const n of baseFiltered) {
      const qty = Math.max(1, n.quantity ?? 1);
      totalUnits += qty;
      if (n.standard === "erc1155") erc1155Units += qty;
      contracts.add(`${n.chain_id}:${n.contract.toLowerCase()}`);
      if (n.wallet_id != null) holdingWallets.add(n.wallet_id);
      if (n.rarity_rank && n.rarity_rank > 0) {
        rankedCount += 1;
        if (bestRank === null || n.rarity_rank < bestRank) {
          bestRank = n.rarity_rank;
          const info = rarityTierInfo(n.rarity_rank, n.rarity_max);
          bestTierLabel = info ? info.tier.toUpperCase() : "Ranked";
        }
      }
    }

    return {
      totalUnits,
      tokenRows: baseFiltered.length,
      bestRank,
      bestTierLabel,
      rankedCount,
      collections: contracts.size,
      erc1155Units,
      walletsHolding: holdingWallets.size,
    };
  }, [baseFiltered]);

  const filtered = useMemo(() => {
    let out = baseFiltered;
    if (tierFilter !== "all") {
      out = out.filter((n) => {
        const info = rarityTierInfo(n.rarity_rank, n.rarity_max);
        if (tierFilter === "unranked") return info == null;
        return info?.tier === tierFilter;
      });
    }
    const sorted = [...out];
    if (sortMode === "rarest") {
      sorted.sort((a, b) => {
        const ra = a.rarity_rank && a.rarity_rank > 0 ? a.rarity_rank : Number.MAX_SAFE_INTEGER;
        const rb = b.rarity_rank && b.rarity_rank > 0 ? b.rarity_rank : Number.MAX_SAFE_INTEGER;
        return ra - rb;
      });
    } else if (sortMode === "commonest") {
      sorted.sort((a, b) => {
        const ra = a.rarity_rank && a.rarity_rank > 0 ? a.rarity_rank : -1;
        const rb = b.rarity_rank && b.rarity_rank > 0 ? b.rarity_rank : -1;
        return rb - ra;
      });
    } else if (sortMode === "token_id") {
      sorted.sort((a, b) => {
        try {
          const ba = BigInt(a.token_id);
          const bb = BigInt(b.token_id);
          return ba < bb ? -1 : ba > bb ? 1 : 0;
        } catch {
          return a.token_id.localeCompare(b.token_id);
        }
      });
    }
    return sorted;
  }, [baseFiltered, tierFilter, sortMode]);

  async function enrichRarity() {
    setEnriching(true);
    setErr(null);
    try {
      const updated = await ipc<number>("nft_enrich_rarity", {
        walletId: walletId ? Number(walletId) : null,
        chainId: chainFilter ? Number(chainFilter) : null,
      });
      await load();
      pushToast(`Synced OpenRarity ranks for ${updated} NFT(s).`, "ok");
    } catch (e) {
      setErr(String(e));
    } finally {
      setEnriching(false);
    }
  }

  function explorerTokenUrl(chain: ChainRow | undefined, n: NftItem): string | null {
    if (!chain?.explorer) return null;
    const base = chain.explorer.replace(/\/+$/, "");
    return `${base}/token/${n.contract}?a=${n.token_id}`;
  }

  const tierPills: { key: TierFilter; label: string }[] = [
    { key: "all", label: "All" },
    { key: "legendary", label: "Legendary" },
    { key: "epic", label: "Epic" },
    { key: "rare", label: "Rare" },
    { key: "common", label: "Common" },
    { key: "unranked", label: "Unranked" },
  ];

  return (
    <div className="p-6 space-y-4">
      <PageHeader
        suite="Portfolio"
        title="Portfolio & Gallery"
        subtitle="Held NFT inventory with OpenRarity ranks, tier breakdown & ERC-721 / ERC-1155 balances"
        action={
          <div className="flex items-center gap-2">
            <button
              onClick={() => void enrichRarity()}
              disabled={enriching || items.length === 0}
              className="inline-flex items-center gap-1.5 rounded-lg border border-line bg-card px-3 py-2 text-[13px] text-fg hover:border-muted/40 disabled:opacity-50"
            >
              {enriching ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Sparkles className="h-3.5 w-3.5 text-accent" />
              )}
              Sync OpenRarity
            </button>
            <button
              onClick={() => void load()}
              className="inline-flex items-center gap-1.5 rounded-lg border border-line bg-card px-3 py-2 text-[13px] text-fg hover:border-muted/40"
            >
              <RefreshCw className="h-3.5 w-3.5" />
              Refresh
            </button>
          </div>
        }
      />

      {/* 6 Velox-style Portfolio KPI Summary Tiles */}
      <dl className="grid grid-cols-2 gap-3 md:grid-cols-3 xl:grid-cols-6">
        {[
          {
            label: "Total Owned",
            value: portfolioStats.totalUnits.toLocaleString(),
            sub: `${portfolioStats.tokenRows} distinct token(s)`,
          },
          {
            label: "Best Rarity",
            value: portfolioStats.bestRank != null ? `#${portfolioStats.bestRank}` : "—",
            sub: portfolioStats.bestTierLabel,
          },
          {
            label: "Ranked",
            value: `${portfolioStats.rankedCount}/${portfolioStats.tokenRows}`,
            sub: `${tierCounts.unranked} unranked`,
          },
          {
            label: "Collections",
            value: portfolioStats.collections.toLocaleString(),
            sub: `${chainsWithItems.length} active chain(s)`,
          },
          {
            label: "ERC-1155 Units",
            value: portfolioStats.erc1155Units.toLocaleString(),
            sub: "multi-edition balance",
          },
          {
            label: "Wallets Holding",
            value: portfolioStats.walletsHolding.toLocaleString(),
            sub: `of ${wallets.length} total wallet(s)`,
          },
        ].map((tile) => (
          <div
            key={tile.label}
            className="rounded-[14px] border border-line bg-card px-4 py-3"
          >
            <dt className="font-mono text-[10px] font-semibold uppercase tracking-[0.08em] text-muted">
              {tile.label}
            </dt>
            <dd className="mt-1 flex flex-col">
              <span className="font-mono text-[20px] font-semibold tabular-nums text-fg">
                {tile.value}
              </span>
              <span className="truncate text-[11px] text-muted">{tile.sub}</span>
            </dd>
          </div>
        ))}
      </dl>

      {/* Filter Bar */}
      <div className="flex flex-wrap gap-2">
        <select
          value={walletGroupFilter}
          onChange={(e) => {
            const v = e.target.value;
            setWalletGroupFilter(v === "all" || v === "ungrouped" ? v : Number(v));
          }}
          className="rounded-lg border border-line bg-card px-3 py-2 text-[13px] outline-none focus:border-accent"
        >
          <option value="all">All groups ({wallets.length})</option>
          <option value="ungrouped">
            Ungrouped ({wallets.filter((w) => w.group_id == null).length})
          </option>
          {groups.map((g) => (
            <option key={g.id} value={g.id}>
              {g.name} ({g.wallet_count})
            </option>
          ))}
        </select>
        <select
          value={walletId}
          onChange={(e) => setWalletId(e.target.value)}
          className="rounded-lg border border-line bg-card px-3 py-2 text-[13px] outline-none focus:border-accent"
        >
          <option value="">All wallets</option>
          {formWallets.map((w) => {
            const g = w.group_id != null ? groupNames.get(w.group_id) : null;
            return (
              <option key={w.id} value={w.id}>
                {g ? `${w.label} [${g}] (${shortAddress(w.address)})` : `${w.label} (${shortAddress(w.address)})`}
              </option>
            );
          })}
        </select>
        <select
          value={chainFilter}
          onChange={(e) => setChainFilter(e.target.value)}
          className="rounded-lg border border-line bg-card px-3 py-2 text-[13px] outline-none focus:border-accent"
        >
          <option value="">All chains</option>
          {chainsWithItems.map((c) => (
            <option key={c.id} value={c.chain_id}>
              {c.name}
            </option>
          ))}
        </select>
        <select
          value={sortMode}
          onChange={(e) => setSortMode(e.target.value as SortMode)}
          className="rounded-lg border border-line bg-card px-3 py-2 text-[13px] outline-none focus:border-accent"
        >
          <option value="recent">Sort: Recently cached</option>
          <option value="rarest">Sort: Rarest first</option>
          <option value="commonest">Sort: Commonest first</option>
          <option value="token_id">Sort: Token ID ↑</option>
        </select>
        <label className="flex min-w-48 flex-1 items-center gap-2 rounded-lg border border-line bg-card px-3 py-2 focus-within:border-accent">
          <Search className="h-3.5 w-3.5 shrink-0 text-muted" />
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search name / token id / contract…"
            className="w-full bg-transparent text-[13px] outline-none placeholder:text-muted"
          />
          {query ? (
            <button
              onClick={() => setQuery("")}
              className="text-[11px] text-muted hover:text-fg"
            >
              clear
            </button>
          ) : null}
        </label>
      </div>

      {/* Tier Filter Pills + Grid/Table View Toggle */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-1.5">
          {tierPills.map((p) => {
            const active = tierFilter === p.key;
            return (
              <button
                key={p.key}
                onClick={() => setTierFilter(p.key)}
                className={cn(
                  "rounded-lg border px-2.5 py-1.5 text-[12px] font-medium transition-colors",
                  active
                    ? "border-accent bg-accent/15 text-fg"
                    : "border-line bg-card text-muted hover:text-fg",
                )}
              >
                {p.label}{" "}
                <span className="ml-0.5 font-mono text-[11px] opacity-80">
                  ({tierCounts[p.key]})
                </span>
              </button>
            );
          })}
        </div>

        <div className="flex items-center gap-1 rounded-lg border border-line bg-card p-1">
          <button
            onClick={() => setViewMode("grid")}
            title="Card Grid View"
            className={cn(
              "flex items-center gap-1 rounded-md px-2.5 py-1 text-[12px] font-medium transition-colors",
              viewMode === "grid"
                ? "bg-fg text-bg"
                : "text-muted hover:text-fg",
            )}
          >
            <LayoutGrid className="h-3.5 w-3.5" />
            Grid
          </button>
          <button
            onClick={() => setViewMode("table")}
            title="Inventory Table View"
            className={cn(
              "flex items-center gap-1 rounded-md px-2.5 py-1 text-[12px] font-medium transition-colors",
              viewMode === "table"
                ? "bg-fg text-bg"
                : "text-muted hover:text-fg",
            )}
          >
            <List className="h-3.5 w-3.5" />
            Table
          </button>
        </div>
      </div>

      {err ? <div className="text-[12px] text-danger">{err}</div> : null}

      {filtered.length === 0 ? (
        <div className="rounded-[14px] border border-line bg-card">
          <EmptyState
            title={query || chainFilter || tierFilter !== "all" ? "No matches" : "Gallery is empty"}
            description={
              query || chainFilter || tierFilter !== "all"
                ? "Try clearing the search, rarity tier, or chain filter."
                : "Run a scan or OpenSea sync from NFT Checker to populate your local portfolio."
            }
          />
        </div>
      ) : viewMode === "grid" ? (
        <div className="grid grid-cols-2 gap-3 md:grid-cols-4 lg:grid-cols-6">
          {filtered.map((n) => {
            const chain = chainMap.get(n.chain_id);
            const url = n.opensea_url || explorerTokenUrl(chain, n);
            const stale = Date.now() - n.fetched_at > 24 * 60 * 60 * 1000;
            const key = n.id
              ? `id${n.id}`
              : `${n.chain_id}-${n.contract}-${n.token_id}`;
            const showImage = n.image && !broken.has(key);
            const rInfo = rarityTierInfo(n.rarity_rank, n.rarity_max);
            return (
              <div
                key={key}
                className="group relative overflow-hidden rounded-xl border border-line bg-card transition-colors hover:border-accent/50"
              >
                <div className="relative aspect-square bg-line/40">
                  {showImage ? (
                    <img
                      src={n.image!}
                      alt={n.name || n.token_id}
                      loading="lazy"
                      className="h-full w-full object-cover"
                      onError={() =>
                        setBroken((prev) => {
                          const next = new Set(prev);
                          next.add(key);
                          return next;
                        })
                      }
                    />
                  ) : (
                    <div className="flex h-full items-center justify-center text-[11px] text-muted">
                      no image
                    </div>
                  )}
                  {rInfo ? (
                    <span
                      title={
                        n.rarity_max
                          ? `OpenRarity Rank #${n.rarity_rank} / ${n.rarity_max} (${rInfo.pctLabel})`
                          : `OpenRarity Rank #${n.rarity_rank}`
                      }
                      className={cn(
                        "absolute left-1.5 top-1.5 rounded-md border px-1.5 py-0.5 font-mono text-[9.5px] font-semibold backdrop-blur-sm",
                        rInfo.className,
                      )}
                    >
                      {rInfo.label}
                    </span>
                  ) : null}
                  {n.standard === "erc1155" ? (
                    <span className="absolute bottom-1.5 left-1.5 rounded-md bg-accent/90 px-1.5 py-0.5 font-mono text-[9.5px] font-semibold text-white">
                      ERC-1155 ×{n.quantity ?? 1}
                    </span>
                  ) : null}
                </div>
                {url ? (
                  <button
                    onClick={() => void openUrl(url)}
                    title={n.opensea_url ? "View on OpenSea" : "Open in explorer"}
                    className="absolute right-1.5 top-1.5 rounded-md border border-line bg-bg/90 p-1.5 text-muted opacity-0 transition hover:text-fg group-hover:opacity-100"
                  >
                    <ExternalLink className="h-3.5 w-3.5" />
                  </button>
                ) : null}
                <div className="p-2.5">
                  <div className="truncate text-[12px] font-medium">
                    {n.name || `#${n.token_id}`}
                  </div>
                  <div className="truncate font-mono text-[10px] text-muted">
                    {shortAddress(n.contract, 4)} · #{n.token_id}
                  </div>
                  <div className="mt-1 flex items-center justify-between text-[10px]">
                    <span className="text-muted">
                      {chain?.name || `chain ${n.chain_id}`}
                    </span>
                    <span
                      className={stale ? "text-warn" : "text-muted"}
                      title={new Date(n.fetched_at).toLocaleString()}
                    >
                      {ageLabel(n.fetched_at)}
                    </span>
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      ) : (
        /* Velox-style Held NFT Inventory Table */
        <div className="overflow-hidden rounded-[14px] border border-line bg-card">
          <div className="flex items-center justify-between border-b border-line px-4 py-3">
            <div className="flex items-center gap-2">
              <span className="text-[13px] font-semibold">Held NFT Inventory</span>
              <span className="rounded-md bg-line px-2 py-0.5 font-mono text-[11px] text-muted">
                {filtered.length} {filtered.length === 1 ? "item" : "items"}
              </span>
            </div>
          </div>
          <div className="overflow-x-auto">
            <table className="w-full text-[13px]">
              <thead>
                <tr className="border-b border-line bg-bg/50 text-left text-[11px] uppercase tracking-wide text-muted">
                  <th className="px-4 py-2.5">Token</th>
                  <th className="px-3 py-2.5">Collection / Contract</th>
                  <th className="px-3 py-2.5">Owner Wallet</th>
                  <th className="px-3 py-2.5">Standard</th>
                  <th className="px-4 py-2.5 text-right">Rarity Rank</th>
                </tr>
              </thead>
              <tbody>
                {filtered.map((n) => {
                  const chain = chainMap.get(n.chain_id);
                  const url = n.opensea_url || explorerTokenUrl(chain, n);
                  const w = n.wallet_id != null ? walletMap.get(n.wallet_id) : undefined;
                  const key = n.id
                    ? `id${n.id}`
                    : `${n.chain_id}-${n.contract}-${n.token_id}`;
                  const showImage = n.image && !broken.has(key);
                  const rInfo = rarityTierInfo(n.rarity_rank, n.rarity_max);
                  return (
                    <tr
                      key={key}
                      className="border-b border-line/50 last:border-0 hover:bg-line/20"
                    >
                      <td className="px-4 py-2.5">
                        <div className="flex items-center gap-3">
                          <div className="h-10 w-10 shrink-0 overflow-hidden rounded-lg border border-line bg-line/40">
                            {showImage ? (
                              <img
                                src={n.image!}
                                alt=""
                                className="h-full w-full object-cover"
                              />
                            ) : (
                              <div className="flex h-full items-center justify-center text-[9px] text-muted">
                                NFT
                              </div>
                            )}
                          </div>
                          <div className="min-w-0">
                            {url ? (
                              <button
                                onClick={() => void openUrl(url)}
                                className="flex items-center gap-1 font-medium text-fg hover:text-accent hover:underline"
                              >
                                <span className="truncate">{n.name || `#${n.token_id}`}</span>
                                <ExternalLink className="h-3 w-3 shrink-0 opacity-70" />
                              </button>
                            ) : (
                              <div className="truncate font-medium text-fg">
                                {n.name || `#${n.token_id}`}
                              </div>
                            )}
                            <div className="font-mono text-[10.5px] text-muted">
                              #{n.token_id} · {chain?.name || `Chain ${n.chain_id}`}
                            </div>
                          </div>
                        </div>
                      </td>
                      <td className="px-3 py-2.5">
                        <div className="font-medium">
                          {n.collection_slug || shortAddress(n.contract, 6)}
                        </div>
                        <div className="font-mono text-[11px] text-muted">
                          {shortAddress(n.contract, 6)}
                        </div>
                      </td>
                      <td className="px-3 py-2.5">
                        {w ? (
                          <div>
                            <div className="font-medium">{w.label}</div>
                            <div className="font-mono text-[11px] text-muted">
                              {shortAddress(w.address, 4)}
                            </div>
                          </div>
                        ) : (
                          <span className="text-muted">—</span>
                        )}
                      </td>
                      <td className="px-3 py-2.5">
                        <span className="rounded border border-line bg-bg px-2 py-0.5 font-mono text-[11px]">
                          {(n.standard || "erc721").toUpperCase()}
                          {(n.quantity ?? 1) > 1 ? ` ×${n.quantity}` : ""}
                        </span>
                      </td>
                      <td className="px-4 py-2.5 text-right">
                        {rInfo ? (
                          <span
                            className={cn(
                              "inline-block rounded-md border px-2 py-0.5 font-mono text-[11px] font-semibold",
                              rInfo.className,
                            )}
                          >
                            {rInfo.label}
                          </span>
                        ) : (
                          <span className="font-mono text-[11px] text-muted">
                            Unranked
                          </span>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </div>
      )}
      <div className="text-[12px] text-muted">
        {filtered.length} item(s) shown
        {filtered.length !== items.length ? ` of ${items.length} cached` : " locally"}
      </div>
    </div>
  );
}
