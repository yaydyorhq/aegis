import { useEffect, useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import {
  Command,
  Flame,
  BadgeCheck,
  GalleryVerticalEnd,
  Wallet,
  ChartNoAxesCombined,
  Network,
  Play,
  Lock,
  RefreshCw,
  ArrowDownUp,
  Zap,
  Tag,
  Send,
  Image,
  CreditCard,
  CalendarDays,
  Infinity as InfinityIcon,
  KeyRound,
  LayoutDashboard,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import { pushToast } from "../../components/ui";
import { useVaultStore } from "../../store/app";

type IconType = typeof Wallet;

interface Item {
  key: string;
  label: string;
  hint: string;
  category: "Navigation" | "Actions";
  icon: IconType;
  /** Navigation target — mutually exclusive with `action`. */
  to?: string;
  /** In-place action (queue, vault, rescans) — mutually exclusive with `to`. */
  action?: () => void;
}

export function QuickTaskPalette({ open, onClose }: { open: boolean; onClose: () => void }) {
  const nav = useNavigate();
  const [q, setQ] = useState("");
  const [idx, setIdx] = useState(0);

  // Actions alongside routes: the palette became the keyboard entry point for
  // the app's most-repeated operations, not just a page switcher.
  const items = useMemo<Item[]>(
    () => [
      { key: "nav-dash", label: "Dashboard", hint: "Overview, live balances & gas", category: "Navigation", icon: LayoutDashboard, to: "/" },
      { key: "nav-minting", label: "Mint · Tasks", hint: "Queue & broadcast mint tasks", category: "Navigation", icon: Flame, to: "/minting" },
      { key: "nav-eligible", label: "Mint · Eligibility", hint: "Batch eligibility for wallets", category: "Navigation", icon: BadgeCheck, to: "/eligible" },
      { key: "nav-swap", label: "Swap & Wrap/Unwrap", hint: "Multi-wallet token swap via Relay & WETH9", category: "Navigation", icon: ArrowDownUp, to: "/swap" },
      { key: "nav-instant-sell", label: "Instant Sell", hint: "Dump held NFTs into live OpenSea collection offers", category: "Navigation", icon: Zap, to: "/instant-sell" },
      { key: "nav-bulk-sell", label: "Bulk Sell", hint: "Create Seaport 1.6 listings on OpenSea", category: "Navigation", icon: Tag, to: "/bulk-sell" },
      { key: "nav-transfer", label: "Transfer NFTs", hint: "Batch ERC-721 & ERC-1155 safeTransferFrom", category: "Navigation", icon: Send, to: "/transfer" },
      { key: "nav-gallery", label: "Portfolio / Gallery", hint: "Held NFTs with OpenRarity ranks & tiers", category: "Navigation", icon: Image, to: "/gallery" },
      { key: "nav-nft", label: "NFT Checker", hint: "Scan on-chain or sync OpenSea 721/1155 + Rarity", category: "Navigation", icon: GalleryVerticalEnd, to: "/nft-checker" },
      { key: "nav-pnl-card", label: "PnL · Shareable Card", hint: "Generate Landscape / Portrait PnL PNG card", category: "Navigation", icon: CreditCard, to: "/pnl?tab=card" },
      { key: "nav-pnl-monthly", label: "PnL · Monthly", hint: "Calendar activity & monthly net PnL", category: "Navigation", icon: CalendarDays, to: "/pnl?tab=monthly" },
      { key: "nav-pnl-lifetime", label: "PnL · Lifetime", hint: "All-time collection leaderboard & ROI", category: "Navigation", icon: InfinityIcon, to: "/pnl?tab=lifetime" },
      { key: "nav-pnl", label: "PnL · Collection Scanner", hint: "Tracecard-style Seaport & on-chain PnL", category: "Navigation", icon: ChartNoAxesCombined, to: "/pnl?tab=collection" },
      { key: "nav-wallets", label: "Wallet Profiles", hint: "Create / import / group / fund wallets", category: "Navigation", icon: Wallet, to: "/wallets" },
      { key: "nav-chains", label: "Chains & RPC", hint: "Add or test RPC endpoints", category: "Navigation", icon: Network, to: "/chains" },
      { key: "nav-api", label: "API Settings", hint: "Manage OpenSea, CoinMarketCap & explorer keys", category: "Navigation", icon: KeyRound, to: "/api-settings" },
      {
        key: "act-run-queue",
        label: "Run mint queue",
        hint: "Action — process pending tasks now",
        category: "Actions",
        icon: Play,
        action: () => {
          pushToast("Running mint queue…", "info");
          void ipc("mint_run").catch(() => pushToast("Queue run failed", "error"));
        },
      },
      {
        key: "act-rescan",
        label: "Re-scan portfolio",
        hint: "Action — repeat last Collection PnL scan",
        category: "Actions",
        icon: RefreshCw,
        action: () => {
          pushToast("Portfolio re-scan started", "info");
          void ipc("collection_pnl_rescan")
            .then((r) =>
              pushToast(
                r ? "Portfolio re-scanned" : "Nothing to re-scan yet",
                "ok",
                r ? "result persisted to the dashboard" : "run a Collection PnL scan first",
              ),
            )
            .catch(() => pushToast("Portfolio re-scan failed", "error"));
        },
      },
      {
        key: "act-lock",
        label: "Lock vault",
        hint: "Action — wipe decrypted keys from memory",
        category: "Actions",
        icon: Lock,
        action: () => {
          void useVaultStore
            .getState()
            .lock()
            .then(() => pushToast("Vault locked", "warn", "unlock to sign again"))
            .catch(() => pushToast("Could not lock vault", "error"));
        },
      },
    ],
    [],
  );

  const filtered = useMemo(() => {
    const s = q.trim().toLowerCase();
    if (!s) return items;
    return items.filter(
      (i) => i.label.toLowerCase().includes(s) || i.hint.toLowerCase().includes(s),
    );
  }, [q, items]);

  useEffect(() => {
    if (open) {
      setQ("");
      setIdx(0);
    }
  }, [open]);

  useEffect(() => {
    if (!open) return;
    function onKey(e: KeyboardEvent) {
      if (e.key === "Escape") onClose();
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setIdx((i) => Math.min(i + 1, filtered.length - 1));
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        setIdx((i) => Math.max(i - 1, 0));
      }
      if (e.key === "Enter" && filtered[idx]) {
        const item = filtered[idx];
        if (item.to) nav(item.to);
        else item.action?.();
        onClose();
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, filtered, idx, nav, onClose]);

  if (!open) return null;

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-bg/75 pt-[11vh] backdrop-blur-sm"
      onClick={onClose}
    >
      <div
        className="w-[520px] max-w-[92vw] overflow-hidden rounded-2xl border border-line bg-card shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-center gap-2.5 border-b border-line px-4 py-3.5">
          <Command className="h-4 w-4 text-accent" />
          <input
            autoFocus
            value={q}
            onChange={(e) => {
              setQ(e.target.value);
              setIdx(0);
            }}
            placeholder="Search pages, PnL views, or run a quick action…"
            className="flex-1 bg-transparent text-[14px] text-fg outline-none placeholder:text-muted"
          />
          <kbd className="rounded border border-line bg-bg px-1.5 py-0.5 font-mono text-[10px] text-muted">
            Esc
          </kbd>
        </div>
        <div className="max-h-[380px] overflow-y-auto py-1.5">
          {filtered.length === 0 ? (
            <div className="px-4 py-8 text-center text-[13px] text-muted">
              No matching pages or actions
            </div>
          ) : (
            filtered.map((item, i) => (
              <button
                key={item.key}
                onMouseEnter={() => setIdx(i)}
                onClick={() => {
                  if (item.to) nav(item.to);
                  else item.action?.();
                  onClose();
                }}
                className={`flex w-full items-center gap-3 px-4 py-2.5 text-left transition-colors ${
                  i === idx ? "bg-accent/15" : "hover:bg-line/40"
                }`}
              >
                <div
                  className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border ${
                    i === idx
                      ? "border-accent/40 bg-accent/20 text-accent"
                      : "border-line bg-bg text-muted"
                  }`}
                >
                  <item.icon className="h-4 w-4" />
                </div>
                <div className="min-w-0 flex-1">
                  <div className="text-[13px] font-medium text-fg">
                    {item.label}
                  </div>
                  <div className="truncate text-[11px] text-muted">
                    {item.hint}
                  </div>
                </div>
                <span className="shrink-0 rounded border border-line bg-bg px-1.5 py-0.5 font-mono text-[9.5px] uppercase tracking-wider text-muted">
                  {item.category}
                </span>
              </button>
            ))
          )}
        </div>
      </div>
    </div>
  );
}
