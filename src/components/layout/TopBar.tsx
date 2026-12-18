import { useEffect, useState } from "react";
import { useLocation } from "react-router-dom";
import {
  Lock,
  Minus,
  PanelLeft,
  Search,
  Square,
  Unlock,
  X,
} from "lucide-react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useVaultStore } from "../../store/app";
import { pushToast } from "../ui";

const titles: Record<string, string> = {
  "/": "Dashboard",
  "/activity": "Activity",
  "/wallets": "Wallet Profiles",
  "/minting": "Mint · Tasks",
  "/eligible": "Mint · Eligibility",
  "/nft-checker": "NFT Checker",
  "/gallery": "Portfolio / Gallery",
  "/transfer": "Transfer",
  "/bulk-sell": "Bulk Sell",
  "/instant-sell": "Instant Sell",
  "/swap": "Swap",
  "/pnl": "PnL",
  "/chains": "Chains & RPC",
  "/api-settings": "API Settings",
  "/settings": "Settings",
};

const pnlTabLabels: Record<string, string> = {
  collection: "Collection Scan",
  card: "PnL Card",
  monthly: "Monthly PnL",
  lifetime: "Lifetime PnL",
  portfolio: "Wallet Flow",
};

export function TopBar({
  onQuickTask,
  onToggleSidebar,
}: {
  onQuickTask: () => void;
  onToggleSidebar?: () => void;
}) {
  const { pathname, search } = useLocation();
  const basePage = titles[pathname] ?? "Dashboard";
  const tabParam = new URLSearchParams(search).get("tab");
  const page =
    pathname === "/pnl" && tabParam && pnlTabLabels[tabParam]
      ? `PnL · ${pnlTabLabels[tabParam]}`
      : basePage;

  const win = getCurrentWindow();
  const unlocked = useVaultStore((s) => s.status?.unlocked ?? false);
  const lock = useVaultStore((s) => s.lock);

  const [clock, setClock] = useState(() =>
    new Date().toLocaleTimeString("en-GB", { hour12: false }),
  );

  useEffect(() => {
    const t = setInterval(
      () => setClock(new Date().toLocaleTimeString("en-GB", { hour12: false })),
      1000,
    );
    return () => clearInterval(t);
  }, []);

  /** toggleMaximize + a forced reflow: frameless maximize on Windows can
   *  leave the webview layout at the pre-maximize geometry. */
  async function onToggleMaximize() {
    await win.toggleMaximize();
    requestAnimationFrame(() => {
      document.body.style.width = "100.01%";
      requestAnimationFrame(() => {
        document.body.style.width = "";
      });
    });
  }

  async function onLockVault() {
    if (!unlocked) return;
    try {
      await lock();
      pushToast("Vault locked", "warn", "Unlock passphrase required to sign.");
    } catch {
      /* ignore */
    }
  }

  return (
    <header
      className="flex h-[52px] shrink-0 items-center justify-between border-b border-line bg-panel/90 px-4 backdrop-blur-md"
      data-tauri-drag-region
    >
      <div className="flex items-center gap-2.5">
        {onToggleSidebar ? (
          <button
            type="button"
            onClick={onToggleSidebar}
            title="Toggle Sidebar (Ctrl+B)"
            className="rounded-lg p-1.5 text-muted transition-colors hover:bg-line/60 hover:text-fg"
          >
            <PanelLeft className="h-4 w-4" />
          </button>
        ) : null}
        <div className="h-4 w-px bg-line" />
        <div className="flex items-center gap-2 font-mono text-[11px] uppercase tracking-[0.08em]">
          <span className="text-muted/70">Aegis</span>
          <span className="text-muted/40">/</span>
          <span className="font-semibold text-fg">{page}</span>
        </div>
      </div>

      <div className="flex items-center gap-2.5">
        <button
          onClick={onQuickTask}
          className="flex items-center gap-2 rounded-lg border border-line bg-card px-3 py-1.5 text-[12px] text-muted transition-colors hover:border-accent/50 hover:text-fg"
          title="Quick command & navigation palette (Ctrl+K)"
        >
          <Search className="h-3.5 w-3.5 text-accent" />
          <span className="hidden sm:inline">Quick command…</span>
          <kbd className="rounded border border-line bg-bg px-1.5 py-0.5 font-mono text-[10px]">
            Ctrl+K
          </kbd>
        </button>

        <button
          type="button"
          onClick={() => void onLockVault()}
          disabled={!unlocked}
          title={unlocked ? "Click to lock vault" : "Vault is locked"}
          className="hidden items-center gap-1.5 rounded-lg border border-line bg-card px-2.5 py-1.5 font-mono text-[11px] text-muted transition-colors hover:border-muted/50 hover:text-fg disabled:opacity-60 md:flex"
        >
          {unlocked ? (
            <Unlock className="h-3.5 w-3.5 text-ok" />
          ) : (
            <Lock className="h-3.5 w-3.5 text-warn" />
          )}
          <span>{unlocked ? "Unlocked" : "Locked"}</span>
        </button>

        <span className="hidden font-mono text-[11px] tabular-nums text-muted lg:inline">
          {clock}
        </span>

        <div className="ml-1 flex items-center gap-1 border-l border-line pl-2">
          <button
            onClick={() => void win.minimize()}
            className="flex h-7 w-7 items-center justify-center rounded-md text-muted transition-colors hover:bg-line hover:text-fg"
            title="Minimize"
            aria-label="Minimize"
          >
            <Minus className="h-3.5 w-3.5" />
          </button>
          <button
            onClick={() => void onToggleMaximize()}
            className="flex h-7 w-7 items-center justify-center rounded-md text-muted transition-colors hover:bg-line hover:text-fg"
            title="Maximize / Restore"
            aria-label="Maximize"
          >
            <Square className="h-3 w-3" />
          </button>
          <button
            onClick={() => void win.close()}
            className="flex h-7 w-7 items-center justify-center rounded-md text-muted transition-colors hover:bg-danger hover:text-white"
            title="Close"
            aria-label="Close"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>
    </header>
  );
}
