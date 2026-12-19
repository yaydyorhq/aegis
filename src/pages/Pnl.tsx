import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useSearchParams } from "react-router-dom";
import {
  Calendar,
  ChartNoAxesCombined,
  Check,
  ChevronLeft,
  ChevronRight,
  Copy,
  Download,
  History,
  Image as ImageIcon,
  Infinity as InfinityIcon,
  RefreshCw,
  Share2,
  Trash2,
} from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { ipc } from "../lib/ipc";
import type {
  ChainRow,
  CollectionPnlRecordRow,
  CollectionPnlResult,
  CollectionPnlRow,
  EthUsdtQuote,
  PnlHistoryRow,
  PnlResult,
} from "../lib/types";
import { EmptyState, PageHeader } from "../components/ui";
import { formatEth, shortAddress } from "../lib/utils";
import {
  filterWalletsByGroup,
  groupNameMap,
  useWalletStore,
} from "../store/app";

type GroupFilter = number | "all" | "ungrouped";
type PnlTab = "collection" | "card" | "monthly" | "lifetime" | "portfolio";

function parseEthNum(v: string | null | undefined): number {
  if (!v) return 0;
  const cleaned = v.replace(/,/g, "").trim();
  const n = Number(cleaned);
  return Number.isFinite(n) ? n : 0;
}

function fmtSignedEth(n: number): string {
  if (!Number.isFinite(n) || Math.abs(n) < 1e-9) return "0";
  const sign = n > 0 ? "+" : "-";
  const abs = Math.abs(n);
  return `${sign}${abs >= 100 ? abs.toFixed(2) : abs >= 1 ? abs.toFixed(4) : abs.toFixed(5).replace(/0+$/, "").replace(/\.$/, "")}`;
}

function floorLabel(source: string | null, feeBps: number) {
  if (source === "opensea") return `OpenSea · fee ${feeBps / 100}% applied`;
  if (source === "seaport-sales") return `Cheapest Seaport sale in window · fee ${feeBps / 100}% applied`;
  return source === "window-sales" ? "Cheapest in-window sale" : "Unavailable";
}

function nativeUnit(symbol?: string): string {
  return symbol?.trim().toUpperCase() || "UNKNOWN";
}

function nativeQuote(symbol: string, ethUsd: number | null): number | null {
  return nativeUnit(symbol) === "ETH" ? ethUsd : null;
}

function recordsForUnit(records: CollectionPnlRecordRow[], unit: string) {
  return records.filter((row) => nativeUnit(row.result.native_symbol) === unit);
}

function toggleWallet(selected: Set<number> | null, all: number[], id: number, on: boolean) {
  const next = new Set(selected ?? all);
  if (on) next.add(id);
  else next.delete(id);
  return next;
}

function fmtUsd(ethVal: number, ethPriceUsd: number | null): string {
  if (ethPriceUsd == null || !Number.isFinite(ethPriceUsd) || ethPriceUsd <= 0) {
    return "—";
  }
  const usd = ethVal * ethPriceUsd;
  const sign = usd > 0.005 ? "+" : usd < -0.005 ? "-" : "";
  const abs = Math.abs(usd);
  return `${sign}$${abs.toLocaleString(undefined, {
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  })}`;
}

function flowClass(v: string): string {
  if (v.startsWith("+")) return "text-ok";
  if (v.startsWith("-")) return "text-danger";
  return "text-muted";
}

function fmtTime(ms: number): string {
  return new Date(ms).toLocaleString();
}

const PHASE_LABEL: Record<string, string> = {
  transfers: "Transfer logs",
  txs: "Transactions + Seaport orders",
  balances: "Balances",
  floor: "Floor price",
};

const selectCls =
  "rounded-lg border border-line bg-bg px-3 py-2 text-[13px] outline-none focus:border-accent";
const inputCls =
  "rounded-lg border border-line bg-bg px-3 py-2 text-[13px] outline-none focus:border-accent";
const runBtnCls =
  "flex items-center gap-1.5 rounded-lg bg-fg px-3 py-2 text-[13px] font-semibold text-bg hover:opacity-90 disabled:opacity-40";

function labelCls(on: boolean): string {
  return `cursor-pointer rounded-lg border px-2.5 py-1.5 text-[12px] ${
    on
      ? "border-accent/60 bg-accent/10 text-fg"
      : "border-line bg-bg text-muted hover:text-fg"
  }`;
}

// ───────────────────────── Collection PnL tab ─────────────────────────

interface CollectionProgress {
  phase: string;
  done: number;
  total: number;
}

function CollectionTab({
  onOpenCard,
  ethUsd,
}: {
  onOpenCard: (res: CollectionPnlResult) => void;
  ethUsd: number | null;
}) {
  const { wallets, groups, load: loadWallets } = useWalletStore();
  const [chains, setChains] = useState<ChainRow[]>([]);
  const [chainId, setChainId] = useState("");
  const [contract, setContract] = useState(
    () => localStorage.getItem("pnl.collectionContract") ?? "",
  );
  const [groupFilter, setGroupFilter] = useState<GroupFilter>("all");
  // null = every wallet (auto-includes new ones)
  const [selected, setSelected] = useState<Set<number> | null>(null);
  const [extraText, setExtraText] = useState("");
  const [windowBlocks, setWindowBlocks] = useState(() => {
    const saved = localStorage.getItem("pnl.collectionWindowBlocks.v2");
    return saved !== null ? Number(saved) || 0 : 0;
  });
  const [feePct, setFeePct] = useState(() => {
    const saved = localStorage.getItem("pnl.collectionFeePct");
    return saved !== null ? Number(saved) || 0 : 2.5;
  });
  const [scanning, setScanning] = useState(false);
  const [progress, setProgress] = useState<CollectionProgress | null>(null);
  const [result, setResult] = useState<CollectionPnlResult | null>(null);
  const [err, setErr] = useState<string | null>(null);

  const groupNames = useMemo(() => groupNameMap(groups), [groups]);
  const filtered = useMemo(
    () => filterWalletsByGroup(wallets, groupFilter),
    [wallets, groupFilter],
  );
  const enabledChains = useMemo(() => chains.filter((c) => c.enabled), [chains]);
  const isChecked = (id: number) => selected === null || selected.has(id);
  const selectedCount = filtered.filter((w) => isChecked(w.id)).length;

  useEffect(() => {
    const un = listen<CollectionProgress>("collection-pnl-progress", (e) => {
      setProgress(e.payload);
    });
    return () => {
      void un.then((f) => f());
    };
  }, []);

  useEffect(() => {
    void (async () => {
      try {
        const c = await ipc<ChainRow[]>("chain_list");
        setChains(c);
        await loadWallets();
        const enabled = c.filter((x) => x.enabled);
        setChainId((prev) => {
          if (prev && enabled.some((x) => String(x.chain_id) === prev))
            return prev;
          return enabled[0] ? String(enabled[0].chain_id) : "";
        });
      } catch (e) {
        setErr(String(e));
      }
    })();
  }, [loadWallets]);

  function toggleOne(id: number, on: boolean) {
    setSelected((prev) => toggleWallet(prev, filtered.map((w) => w.id), id, on));
  }

  function toggleAll(on: boolean) {
    setSelected(on ? null : new Set());
  }

  function setWindow(v: number) {
    const n = Math.max(0, Math.min(100_000_000, v || 0));
    setWindowBlocks(n);
    localStorage.setItem("pnl.collectionWindowBlocks.v2", String(n));
  }

  function setFee(v: number) {
    const n = Math.max(0, Math.min(10, Number.isFinite(v) ? v : 0));
    setFeePct(n);
    localStorage.setItem("pnl.collectionFeePct", String(n));
  }

  function saveContract(v: string) {
    setContract(v);
    localStorage.setItem("pnl.collectionContract", v.trim());
  }

  const contractOk = /^0x[0-9a-fA-F]{40}$/.test(contract.trim());
  const canRun = contractOk && !!chainId && selectedCount > 0 && !scanning;

  async function onScan() {
    if (!canRun) return;
    setScanning(true);
    setErr(null);
    setResult(null);
    setProgress({ phase: "transfers", done: 0, total: 0 });
    try {
      const walletIds = filtered
        .filter((w) => isChecked(w.id))
        .map((w) => w.id);
      const extraAddresses = extraText
        .split(/[\s,;]+/)
        .map((s) => s.trim())
        .filter(Boolean);
      const r = await ipc<CollectionPnlResult>("collection_pnl_scan", {
        contract: contract.trim(),
        chainId: Number(chainId),
        walletIds,
        extraAddresses,
        windowBlocks,
        // % → basis points (backend divides by 10_000): 2.5% = 250 bps.
        feeBps: Math.round(feePct * 100),
      });
      setResult(r);
    } catch (e) {
      setErr(String(e));
    } finally {
      setScanning(false);
      setProgress(null);
    }
  }

  const t = result?.totals;

  return (
    <div className="space-y-4">
      {/* controls */}
      <div className="flex flex-wrap items-end gap-2">
        <label className="flex flex-col gap-1 text-[11px] text-muted">
          Chain
          <select
            value={chainId}
            onChange={(e) => setChainId(e.target.value)}
            className={selectCls}
          >
            <option value="">Chain…</option>
            {enabledChains.map((c) => (
              <option key={c.id} value={c.chain_id}>
                {c.name}
              </option>
            ))}
          </select>
        </label>
        <label className="flex min-w-[320px] flex-1 flex-col gap-1 text-[11px] text-muted">
          Collection contract
          <input
            value={contract}
            onChange={(e) => saveContract(e.target.value)}
            placeholder="0x… collection (ERC-721)"
            spellCheck={false}
            className={`${inputCls} font-mono`}
          />
        </label>
        <label className="flex flex-col gap-1 text-[11px] text-muted">
          Window (blocks)
          <input
            type="number"
            min={0}
            max={100_000_000}
            step={10_000}
            value={windowBlocks}
            disabled={scanning}
            onChange={(e) => setWindow(Number(e.target.value))}
            className={`${inputCls} w-28 disabled:opacity-50`}
          />
        </label>
        <label className="flex flex-col gap-1 text-[11px] text-muted">
          Floor fee %
          <input
            type="number"
            min={0}
            max={10}
            step={0.1}
            value={feePct}
            disabled={scanning}
            onChange={(e) => setFee(Number(e.target.value))}
            className={`${inputCls} w-20 disabled:opacity-50`}
          />
        </label>
        <button onClick={onScan} disabled={!canRun} className={runBtnCls}>
          <ChartNoAxesCombined className="h-4 w-4" />
          {scanning ? "Scanning…" : "Run Collection PnL"}
        </button>
      </div>
      <div className="text-[11px] text-muted">
        Window 0 = full history from genesis (recommended). Fast chains matter:
        Robinhood Chain runs ~10 blocks/sec, so 50,000 blocks only covers the
        last ~1.4 hours. Fee % approximates the marketplace fee and is applied
        to floor-based unrealized value (OpenSea stats and in-window Seaport
        sales).
      </div>

      {/* wallet picker */}
      <div className="rounded-[14px] border border-line bg-card">
        <div className="flex flex-wrap items-center gap-2 border-b border-line px-4 py-2.5">
          <select
            value={groupFilter}
            onChange={(e) => {
              const v = e.target.value;
              setGroupFilter(
                v === "all" || v === "ungrouped" ? v : Number(v),
              );
            }}
            className={`${selectCls} w-auto`}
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
          <label className="flex cursor-pointer items-center gap-1.5 text-[12px] text-muted">
            <input
              type="checkbox"
              checked={selected === null && filtered.length > 0}
              onChange={(e) => toggleAll(e.target.checked)}
            />
            select all
          </label>
          <span className="text-[12px] text-muted">
            {selectedCount}/{filtered.length} selected
          </span>
        </div>
        <div className="flex max-h-44 flex-wrap gap-1.5 overflow-y-auto p-3">
          {filtered.map((w) => {
            const g =
              w.group_id != null ? groupNames.get(w.group_id) : null;
            return (
              <label key={w.id} className={labelCls(isChecked(w.id))}>
                <input
                  type="checkbox"
                  className="mr-1.5 align-middle"
                  checked={isChecked(w.id)}
                  disabled={scanning}
                  onChange={(e) => toggleOne(w.id, e.target.checked)}
                />
                {w.label}
                <span className="ml-1 font-mono text-[10px] text-muted">
                  {shortAddress(w.address)}
                </span>
                {g ? <span className="ml-1 text-accent">[{g}]</span> : null}
              </label>
            );
          })}
          {filtered.length === 0 ? (
            <div className="text-[13px] text-muted">No wallets.</div>
          ) : null}
        </div>
        <div className="border-t border-line px-4 py-2.5">
          <textarea
            value={extraText}
            onChange={(e) => setExtraText(e.target.value)}
            placeholder="Extra addresses (one per line) — not stored in the vault"
            spellCheck={false}
            rows={2}
            disabled={scanning}
            className={`${inputCls} w-full resize-y font-mono text-[12px] disabled:opacity-50`}
          />
        </div>
      </div>

      {/* progress */}
      {scanning ? (
        <div className="rounded-[14px] border border-line bg-card p-3 text-[13px] text-muted">
          <div className="mb-1.5 flex items-center justify-between">
            <span>
              {PHASE_LABEL[progress?.phase ?? ""] ?? progress?.phase ?? "…"}
            </span>
            <span className="font-mono text-[11px]">
              {progress && progress.total > 0
                ? `${progress.done}/${progress.total}`
                : ""}
            </span>
          </div>
          <div className="h-1.5 overflow-hidden rounded-full bg-line">
            <div
              className="h-full rounded-full bg-accent transition-all"
              style={{
                width:
                  progress && progress.total > 0
                    ? `${Math.min(100, (progress.done / progress.total) * 100)}%`
                    : "30%",
              }}
            />
          </div>
        </div>
      ) : null}

      {err ? <div className="text-[12px] text-danger">{err}</div> : null}

      {!result && !scanning ? (
        <div className="rounded-[14px] border border-line bg-card">
          <EmptyState
            icon={<ChartNoAxesCombined className="h-8 w-8" />}
            title="Collection PnL"
            description="Pick a collection contract + wallets, then run a scan — mint/buy/sell priced from Seaport orders and tx value."
          />
        </div>
      ) : null}

      {result ? (
        <>
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-[14px] border border-line bg-card px-4 py-3">
            <div>
              <div className="text-[14px] font-semibold">
                {shortAddress(result.contract, 6)}
              </div>
              <div className="font-mono text-[11px] text-muted">
                {result.contract} · blocks {result.from_block.toLocaleString()}–
                {result.to_block.toLocaleString()}
              </div>
            </div>
            <button
              onClick={() => onOpenCard(result)}
              className="flex items-center gap-1.5 rounded-lg border border-accent/50 bg-accent/10 px-3 py-1.5 text-[12px] font-semibold text-accent hover:bg-accent/20"
            >
              <Share2 className="h-3.5 w-3.5" />
              Open in PnL Card
            </button>
          </div>

          {/* header cards */}
          <div className="grid grid-cols-1 gap-4 md:grid-cols-4">
            <div className="rounded-[14px] border border-line bg-card p-4">
              <div className="text-[12px] text-muted">Floor price</div>
              <div className="mt-1 text-[20px] font-semibold">
                {result.floor_eth ? formatEth(result.floor_eth) : "n/a"}{" "}
                <span className="text-[13px] font-normal text-muted">
                  {result.floor_eth ? result.native_symbol : ""}
                </span>
              </div>
              <div className="mt-0.5 text-[11px] text-muted">
                {floorLabel(result.floor_source, result.fee_bps)}
              </div>
            </div>
            <div className="rounded-[14px] border border-line bg-card p-4">
              <div className="text-[12px] text-muted">Net PnL</div>
              <div
                className={`mt-1 text-[20px] font-semibold ${
                  t?.net_eth ? flowClass(t.net_eth) : "text-muted"
                }`}
                title={t?.net_eth ?? undefined}
              >
                {t?.net_eth != null ? formatEth(t.net_eth) : "n/a"}{" "}
                <span className="text-[13px] font-normal text-muted">
                  {result.native_symbol}
                </span>
              </div>
              <div className="mt-0.5 text-[11px] text-muted">
                {t?.net_eth != null && nativeQuote(result.native_symbol, ethUsd)
                  ? `${fmtUsd(parseEthNum(t.net_eth), ethUsd)} · `
                  : ""}
                realized + unrealized − gas
              </div>
            </div>
            <div className="rounded-[14px] border border-line bg-card p-4">
              <div className="text-[12px] text-muted">ROI</div>
              <div
                className={`mt-1 text-[20px] font-semibold ${
                  t?.roi_pct == null
                    ? "text-muted"
                    : t.roi_pct >= 0
                      ? "text-ok"
                      : "text-danger"
                }`}
              >
                {t?.roi_pct != null
                  ? `${t.roi_pct >= 0 ? "+" : ""}${t.roi_pct.toFixed(1)}%`
                  : "n/a"}
              </div>
              <div className="mt-0.5 text-[11px] text-muted">
                net ÷ (spent + gas)
              </div>
            </div>
            <div className="rounded-[14px] border border-line bg-card p-4">
              <div className="text-[12px] text-muted">Holding</div>
              <div className="mt-1 text-[20px] font-semibold">
                {t?.balance ?? 0}{" "}
                <span className="text-[13px] font-normal text-muted">
                  tokens
                </span>
              </div>
              <div className="mt-0.5 text-[11px] text-muted">
                {t?.minted ?? 0} minted · {t?.bought ?? 0} bought ·{" "}
                {t?.sold ?? 0} sold
              </div>
            </div>
          </div>

          {/* money strip */}
          <div className="rounded-[14px] border border-line bg-card">
            <div className="grid grid-cols-2 gap-y-3 p-4 sm:grid-cols-3 lg:grid-cols-6">
              {[
                ["Spent", `${t ? formatEth(t.spent_eth) : "0"} ${result.native_symbol}`],
                ["Realized", t ? formatEth(t.realized_eth) : "0"],
                ["Unrealized", t?.unrealized_eth != null ? formatEth(t.unrealized_eth) : "n/a"],
                ["Gas", `${t ? formatEth(t.gas_eth) : "0"} ${result.native_symbol}`],
                ["Wallets", String(t?.wallets ?? 0)],
                [
                  "Unpriced sales",
                  t && t.unpriced_sales > 0
                    ? String(t.unpriced_sales)
                    : "0",
                ],
              ].map(([k, v]) => (
                <div key={k}>
                  <div className="text-[11px] text-muted">{k}</div>
                  <div
                    className={`text-[15px] font-semibold ${
                      k === "Realized" || k === "Unrealized"
                        ? flowClass(String(v))
                        : ""
                    }`}
                  >
                    {v}
                  </div>
                </div>
              ))}
            </div>
          </div>

          {/* warnings + model note */}
          {result.warnings.length > 0 ? (
            <div className="rounded-[14px] border border-warn/30 bg-warn/10 p-3 text-[12px] text-warn">
              <ul className="list-inside list-disc space-y-0.5">
                {result.warnings.map((w, i) => (
                  <li key={i}>{w}</li>
                ))}
              </ul>
            </div>
          ) : null}
          <div className="rounded-[14px] border border-line bg-card p-3 text-[12px] text-muted">
            Pricing from Seaport <code>OrderFulfilled</code> logs + tx
            value/gas (native currency only, no explorer). Realized = proceeds −
            basis; unrealized = floor × in-window holdings − basis. Holdings
            that predate the window have no tracked basis and are excluded from
            unrealized (flagged per wallet). Blocks{" "}
            {result.from_block.toLocaleString()}–
            {result.to_block.toLocaleString()}.
          </div>

          {/* per-wallet table */}
          <div className="rounded-[14px] border border-line bg-card">
            <div className="border-b border-line px-4 py-2.5 text-[12px] font-semibold">
              Per-wallet ({result.rows.length})
            </div>
            <div className="overflow-x-auto">
              <table className="w-full text-[13px]">
                <thead>
                  <tr className="border-b border-line/60 text-left text-[11px] uppercase tracking-wide text-muted">
                    <th className="px-4 py-2">Wallet</th>
                    <th className="px-2 py-2 text-right">Mint</th>
                    <th className="px-2 py-2 text-right">Buy</th>
                    <th className="px-2 py-2 text-right">Sold</th>
                    <th className="px-2 py-2 text-right">Hold</th>
                    <th className="px-2 py-2 text-right">Spent</th>
                    <th className="px-2 py-2 text-right">Gas</th>
                    <th className="px-2 py-2 text-right">Realized</th>
                    <th className="px-2 py-2 text-right">Unrealized</th>
                    <th className="px-2 py-2 text-right">Net</th>
                    <th className="px-2 py-2 text-right">ROI %</th>
                    <th className="px-2 py-2 text-right">⚠</th>
                  </tr>
                </thead>
                <tbody>
                  {result.rows.map((r: CollectionPnlRow) => (
                    <tr
                      key={`${r.wallet_id ?? "x"}-${r.address}`}
                      className="border-b border-line/40 last:border-0"
                    >
                      <td className="px-4 py-2">
                        <div className="font-medium">{r.label}</div>
                        <div className="font-mono text-[10px] text-muted">
                          {shortAddress(r.address)}
                          {r.out_of_window > 0
                            ? ` · ${r.out_of_window} pre-window`
                            : ""}
                        </div>
                      </td>
                      <td className="px-2 py-2 text-right font-mono tabular-nums">{r.minted}</td>
                      <td className="px-2 py-2 text-right font-mono tabular-nums">{r.bought}</td>
                      <td className="px-2 py-2 text-right font-mono tabular-nums">{r.sold}</td>
                      <td className="px-2 py-2 text-right font-mono tabular-nums">
                        {r.balance_known
                          ? r.balance
                          : `~${r.holding}`}
                      </td>
                      <td className="px-2 py-2 text-right font-mono tabular-nums" title={r.spent_eth}>
                        {formatEth(r.spent_eth)}
                      </td>
                      <td className="px-2 py-2 text-right font-mono tabular-nums text-muted" title={r.gas_eth}>
                        {formatEth(r.gas_eth)}
                      </td>
                      <td
                        className={`px-2 py-2 text-right font-mono tabular-nums ${flowClass(r.realized_eth)}`}
                        title={r.realized_eth}
                      >
                        {formatEth(r.realized_eth)}
                      </td>
                      <td
                        className={`px-2 py-2 text-right font-mono tabular-nums ${
                          r.unrealized_eth == null
                            ? "text-muted"
                            : flowClass(r.unrealized_eth)
                        }`}
                        title={r.unrealized_eth ?? undefined}
                      >
                        {r.unrealized_eth != null ? formatEth(r.unrealized_eth) : "n/a"}
                      </td>
                      <td
                        className={`px-2 py-2 text-right font-mono font-semibold tabular-nums ${
                          r.net_eth == null ? "text-muted" : flowClass(r.net_eth)
                        }`}
                        title={r.net_eth ?? undefined}
                      >
                        {r.net_eth != null ? formatEth(r.net_eth) : "n/a"}
                      </td>
                      <td className="px-2 py-2 text-right">
                        {r.roi_pct != null
                          ? `${r.roi_pct >= 0 ? "+" : ""}${r.roi_pct.toFixed(1)}`
                          : "—"}
                      </td>
                      <td
                        className="px-2 py-2 text-right text-warn"
                        title={
                          r.basis_incomplete
                            ? "cost basis incomplete"
                            : r.unpriced_sales > 0
                              ? `${r.unpriced_sales} unpriced sale(s)`
                              : ""
                        }
                      >
                        {r.basis_incomplete || r.unpriced_sales > 0 ? "⚠" : ""}
                      </td>
                    </tr>
                  ))}
                  {/* totals */}
                  <tr className="border-t border-line bg-bg/50 font-semibold">
                    <td className="px-4 py-2 text-[12px]">Total</td>
                    <td className="px-2 py-2 text-right text-[12px]">
                      {t?.minted ?? 0}
                    </td>
                    <td className="px-2 py-2 text-right text-[12px]">
                      {t?.bought ?? 0}
                    </td>
                    <td className="px-2 py-2 text-right text-[12px]">
                      {t?.sold ?? 0}
                    </td>
                    <td className="px-2 py-2 text-right text-[12px]">
                      {t?.balance ?? 0}
                    </td>
                    <td className="px-2 py-2 text-right font-mono tabular-nums text-[12px]" title={t?.spent_eth}>
                      {t ? formatEth(t.spent_eth) : "0"}
                    </td>
                    <td className="px-2 py-2 text-right font-mono tabular-nums text-[12px] text-muted" title={t?.gas_eth}>
                      {t ? formatEth(t.gas_eth) : "0"}
                    </td>
                    <td
                      className={`px-2 py-2 text-right font-mono tabular-nums text-[12px] ${
                        t ? flowClass(t.realized_eth) : ""
                      }`}
                      title={t?.realized_eth}
                    >
                      {t ? formatEth(t.realized_eth) : "0"}
                    </td>
                    <td
                      className={`px-2 py-2 text-right font-mono tabular-nums text-[12px] ${
                        t?.unrealized_eth ? flowClass(t.unrealized_eth) : "text-muted"
                      }`}
                      title={t?.unrealized_eth ?? undefined}
                    >
                      {t?.unrealized_eth != null ? formatEth(t.unrealized_eth) : "n/a"}
                    </td>
                    <td
                      className={`px-2 py-2 text-right font-mono tabular-nums text-[12px] ${
                        t?.net_eth ? flowClass(t.net_eth) : "text-muted"
                      }`}
                      title={t?.net_eth ?? undefined}
                    >
                      {t?.net_eth != null ? formatEth(t.net_eth) : "n/a"}
                    </td>
                    <td className="px-2 py-2 text-right text-[12px]">
                      {t?.roi_pct != null
                        ? `${t.roi_pct >= 0 ? "+" : ""}${t.roi_pct.toFixed(1)}`
                        : "—"}
                    </td>
                    <td className="px-2 py-2 text-right text-[12px] text-warn">
                      {t?.basis_incomplete ? "⚠" : ""}
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </div>
        </>
      ) : null}
    </div>
  );
}

// ───────────────────────── Portfolio tab ─────────────────────────

function PortfolioTab() {
  const { wallets, groups, load: loadWallets } = useWalletStore();
  const [chains, setChains] = useState<ChainRow[]>([]);
  const [walletId, setWalletId] = useState("");
  const [chainId, setChainId] = useState("");
  const [result, setResult] = useState<PnlResult | null>(null);
  const [history, setHistory] = useState<PnlHistoryRow[]>([]);
  const [scanning, setScanning] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [walletGroupFilter, setWalletGroupFilter] = useState<GroupFilter>("all");
  const [windowBlocks, setWindowBlocks] = useState(() => {
    const saved = localStorage.getItem("pnl.windowBlocks");
    return saved ? Number(saved) || 50_000 : 50_000;
  });

  const groupNames = useMemo(() => groupNameMap(groups), [groups]);
  const formWallets = useMemo(
    () => filterWalletsByGroup(wallets, walletGroupFilter),
    [wallets, walletGroupFilter],
  );
  const enabledChains = useMemo(() => chains.filter((c) => c.enabled), [chains]);

  const loadHistory = useCallback(async (wid: string) => {
    if (!wid) {
      setHistory([]);
      return;
    }
    try {
      setHistory(
        await ipc<PnlHistoryRow[]>("pnl_history", {
          walletId: Number(wid),
          limit: 20,
        }),
      );
    } catch {
      setHistory([]);
    }
  }, []);

  const load = useCallback(async () => {
    try {
      const c = await ipc<ChainRow[]>("chain_list");
      setChains(c);
      await loadWallets();
      const enabled = c.filter((x) => x.enabled);
      setChainId((prev) => {
        if (prev && enabled.some((x) => String(x.chain_id) === prev)) return prev;
        return enabled[0] ? String(enabled[0].chain_id) : "";
      });
      setWalletId((prev) => {
        if (prev) return prev;
        const w = useWalletStore.getState().wallets;
        return w[0] ? String(w[0].id) : "";
      });
    } catch (e) {
      setErr(String(e));
    }
  }, [loadWallets]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    void loadHistory(walletId);
  }, [walletId, loadHistory]);

  function onWindowChange(v: number) {
    const n = Math.max(1_000, Math.min(5_000_000, v || 1_000));
    setWindowBlocks(n);
    localStorage.setItem("pnl.windowBlocks", String(n));
  }

  async function onScan() {
    if (!walletId || !chainId) return;
    setScanning(true);
    setErr(null);
    setResult(null);
    try {
      const r = await ipc<PnlResult>("pnl_scan", {
        walletId: Number(walletId),
        chainId: Number(chainId),
        windowBlocks,
      });
      setResult(r);
      await loadHistory(walletId);
    } catch (e) {
      setErr(String(e));
    } finally {
      setScanning(false);
    }
  }

  const sourceLabel =
    result?.source === "explorer"
      ? "Explorer API"
      : result?.source === "logs"
        ? "RPC log scan"
        : "Native only";

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap gap-2">
        <select
          value={walletGroupFilter}
          onChange={(e) => {
            const v = e.target.value;
            setWalletGroupFilter(v === "all" || v === "ungrouped" ? v : Number(v));
          }}
          className={selectCls}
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
          className={selectCls}
        >
          <option value="">Wallet…</option>
          {formWallets.map((w) => {
            const g = w.group_id != null ? groupNames.get(w.group_id) : null;
            return (
              <option key={w.id} value={w.id}>
                {g
                  ? `${w.label} [${g}] (${shortAddress(w.address)})`
                  : `${w.label} (${shortAddress(w.address)})`}
              </option>
            );
          })}
        </select>
        <select
          value={chainId}
          onChange={(e) => setChainId(e.target.value)}
          className={selectCls}
        >
          <option value="">Chain…</option>
          {enabledChains.map((c) => (
            <option key={c.id} value={c.chain_id}>
              {c.name}
            </option>
          ))}
        </select>
        <label className="flex items-center gap-1.5 text-[13px] text-muted">
          Window
          <input
            type="number"
            min={1_000}
            max={5_000_000}
            step={10_000}
            value={windowBlocks}
            disabled={scanning}
            onChange={(e) => onWindowChange(Number(e.target.value))}
            className="w-24 rounded-lg border border-line bg-bg px-2 py-2 text-[13px] outline-none focus:border-accent disabled:opacity-50"
          />
          <span className="text-[11px]">blocks</span>
        </label>
        <button
          onClick={onScan}
          disabled={scanning || !walletId || !chainId}
          className={runBtnCls}
        >
          <ChartNoAxesCombined className="h-4 w-4" />
          {scanning ? "Scanning…" : "Run PnL scan"}
        </button>
      </div>

      {scanning ? (
        <div className="rounded-[14px] border border-line bg-card p-3 text-[13px] text-muted">
          Scanning wallet… fetching balances and windowed flows.
        </div>
      ) : null}

      {err ? <div className="text-[12px] text-danger">{err}</div> : null}

      {!result && history.length === 0 ? (
        <div className="rounded-[14px] border border-line bg-card">
          <EmptyState
            icon={<ChartNoAxesCombined className="h-8 w-8" />}
            title="PnL data source not connected"
            description="Select a wallet and chain, then run a portfolio + net-flow scan."
          />
        </div>
      ) : (
        <div className="space-y-4">
          {result ? (
            <>
              <div className="grid grid-cols-1 gap-4 md:grid-cols-4">
                <div className="rounded-[14px] border border-line bg-card p-4">
                  <div className="text-[12px] text-muted">Source</div>
                  <div className="mt-1 text-[20px] font-semibold">{sourceLabel}</div>
                  <div className="mt-0.5 text-[11px] text-muted">
                    {result.status} · blocks {result.from_block}–{result.to_block}
                  </div>
                </div>
                <div className="rounded-[14px] border border-line bg-card p-4">
                  <div className="text-[12px] text-muted">Native balance</div>
                  <div className="mt-1 text-[20px] font-semibold">
                    {result.native_balance}{" "}
                    <span className="text-[13px] font-normal text-muted">
                      {result.native_symbol}
                    </span>
                  </div>
                </div>
                <div className="rounded-[14px] border border-line bg-card p-4">
                  <div className="text-[12px] text-muted">Net native flow (window)</div>
                  <div
                    className={`mt-1 text-[20px] font-semibold ${
                      result.net_native_flow
                        ? flowClass(result.net_native_flow)
                        : "text-muted"
                    }`}
                  >
                    {result.net_native_flow ?? "n/a"}
                  </div>
                  <div className="mt-0.5 text-[11px] text-muted">
                    {result.window_blocks.toLocaleString()} blocks
                  </div>
                </div>
                <div className="rounded-[14px] border border-line bg-card p-4">
                  <div className="text-[12px] text-muted">Realized PnL</div>
                  <div className="mt-1 text-[20px] font-semibold">
                    {result.realized_eth}
                  </div>
                  <div className="mt-0.5 text-[11px] text-muted">
                    cost basis not tracked
                  </div>
                </div>
              </div>

              <div className="rounded-[14px] border border-line bg-card">
                <div className="border-b border-line px-4 py-2.5 text-[12px] font-semibold">
                  Token positions ({result.tokens.length})
                </div>
                {result.tokens.length === 0 ? (
                  <div className="px-4 py-4 text-[13px] text-muted">
                    No ERC-20 tokens found in this window.
                  </div>
                ) : (
                  <>
                    <div className="grid grid-cols-12 border-b border-line/60 px-4 py-2 text-[11px] uppercase tracking-wide text-muted">
                      <div className="col-span-4">Token</div>
                      <div className="col-span-3">Balance</div>
                      <div className="col-span-3">Net flow (window)</div>
                      <div className="col-span-2 text-right">Contract</div>
                    </div>
                    {result.tokens.map((t) => (
                      <div
                        key={t.contract}
                        className="grid grid-cols-12 border-b border-line/60 px-4 py-2.5 text-[13px] last:border-0"
                      >
                        <div className="col-span-4 truncate font-medium">
                          {t.symbol}
                        </div>
                        <div className="col-span-3">{t.balance}</div>
                        <div className={`col-span-3 ${flowClass(t.net_flow)}`}>
                          {t.net_flow}
                        </div>
                        <div className="col-span-2 truncate text-right font-mono text-[11px] text-muted">
                          {shortAddress(t.contract, 4)}
                        </div>
                      </div>
                    ))}
                  </>
                )}
              </div>

              {result.note ? (
                <div className="rounded-[14px] border border-warn/30 bg-warn/10 p-3 text-[12px] text-warn">
                  {result.note}
                </div>
              ) : null}
            </>
          ) : null}

          <div className="rounded-[14px] border border-line bg-card">
            <div className="flex items-center gap-1.5 border-b border-line px-4 py-2.5 text-[12px] font-semibold">
              <History className="h-3.5 w-3.5" />
              Scan history ({history.length})
            </div>
            {history.length === 0 ? (
              <div className="px-4 py-4 text-[13px] text-muted">No scans yet.</div>
            ) : (
              <div className="overflow-x-auto">
                <table className="w-full text-[13px]">
                  <thead>
                    <tr className="border-b border-line/60 text-left text-[11px] uppercase tracking-wide text-muted">
                      <th className="px-4 py-2">When</th>
                      <th className="px-4 py-2">Status</th>
                      <th className="px-4 py-2">Source</th>
                      <th className="px-4 py-2">Native balance</th>
                      <th className="px-4 py-2">Net flow</th>
                      <th className="px-4 py-2">Tokens</th>
                      <th className="px-4 py-2">Window</th>
                    </tr>
                  </thead>
                  <tbody>
                    {history.map((h) => (
                      <tr key={h.id} className="border-b border-line/40 last:border-0">
                        <td className="whitespace-nowrap px-4 py-2 text-muted">
                          {fmtTime(h.scanned_at)}
                        </td>
                        <td className="px-4 py-2 capitalize">{h.status}</td>
                        <td className="px-4 py-2">
                          {h.summary?.source === "explorer"
                            ? "Explorer"
                            : h.summary?.source === "logs"
                              ? "Logs"
                              : (h.summary?.source ?? "—")}
                        </td>
                        <td className="px-4 py-2">
                          {h.summary?.native_balance ?? "—"}{" "}
                          <span className="text-muted">
                            {h.summary?.native_symbol}
                          </span>
                        </td>
                        <td
                          className={`px-4 py-2 ${
                            h.summary?.net_native_flow
                              ? flowClass(h.summary.net_native_flow)
                              : "text-muted"
                          }`}
                        >
                          {h.summary?.net_native_flow ?? "n/a"}
                        </td>
                        <td className="px-4 py-2">
                          {h.summary?.token_count ?? "—"}
                        </td>
                        <td className="px-4 py-2 text-muted">
                          {h.summary?.window_blocks
                            ? h.summary.window_blocks.toLocaleString()
                            : "—"}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

// ───────────────────────── PnL Card tab (Landscape 959×600 & Portrait 600×959) ─────────────────────────

type CardOrientation = "landscape" | "portrait";
type CardThemeKey = "obsidian" | "emerald" | "crimson" | "indigo";

const CARD_THEMES: Record<
  CardThemeKey,
  { label: string; stops: [string, string, string]; glow: string }
> = {
  obsidian: {
    label: "Velox Obsidian",
    stops: ["#090b10", "#101521", "#07090e"],
    glow: "rgba(91, 138, 255, 0.22)",
  },
  emerald: {
    label: "Emerald Cyber",
    stops: ["#06110e", "#0b221a", "#050c09"],
    glow: "rgba(34, 197, 94, 0.26)",
  },
  crimson: {
    label: "Crimson Dusk",
    stops: ["#14080c", "#240e16", "#0b0507"],
    glow: "rgba(244, 63, 94, 0.24)",
  },
  indigo: {
    label: "Royal Indigo",
    stops: ["#0b0918", "#171332", "#070610"],
    glow: "rgba(139, 92, 246, 0.26)",
  },
};

interface CardFields {
  collectionName: string;
  subtitle: string;
  nativeSymbol: string;
  netEth: number;
  realizedEth: number;
  unrealizedEth: number;
  investedEth: number;
  roiPct: number | null;
  holding: number;
  sold: number;
}

function fieldsFromResult(res: CollectionPnlResult): CardFields {
  const t = res.totals;
  const spent = parseEthNum(t.spent_eth);
  const gas = parseEthNum(t.gas_eth);
  const realized = parseEthNum(t.realized_eth);
  const unrealized = parseEthNum(t.unrealized_eth);
  const net =
    t.net_eth != null ? parseEthNum(t.net_eth) : realized + unrealized - gas;
  return {
    collectionName: shortAddress(res.contract, 6),
    subtitle: `${t.wallets} wallet${t.wallets === 1 ? "" : "s"} · ${shortAddress(res.contract, 4)}`,
    nativeSymbol: nativeUnit(res.native_symbol),
    netEth: net,
    realizedEth: realized,
    unrealizedEth: unrealized,
    investedEth: spent + gas,
    roiPct: t.roi_pct,
    holding: t.balance,
    sold: t.sold,
  };
}

function drawRoundedRect(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  r: number,
) {
  ctx.beginPath();
  ctx.moveTo(x + r, y);
  ctx.lineTo(x + w - r, y);
  ctx.quadraticCurveTo(x + w, y, x + w, y + r);
  ctx.lineTo(x + w, y + h - r);
  ctx.quadraticCurveTo(x + w, y + h, x + w - r, y + h);
  ctx.lineTo(x + r, y + h);
  ctx.quadraticCurveTo(x, y + h, x, y + h - r);
  ctx.lineTo(x, y + r);
  ctx.quadraticCurveTo(x, y, x + r, y);
  ctx.closePath();
}

function PnlCardTab({
  records,
  initialResult,
  ethUsd: ethPrice,
  onReloadRecords,
}: {
  records: CollectionPnlRecordRow[];
  initialResult: CollectionPnlResult | null;
  ethUsd: number | null;
  onReloadRecords: () => void;
}) {
  const [orientation, setOrientation] = useState<CardOrientation>("landscape");
  const [cardTheme, setCardTheme] = useState<CardThemeKey>("obsidian");
  const [copiedCard, setCopiedCard] = useState(false);
  const [selectedRecordId, setSelectedRecordId] = useState<string>("latest");
  const [fields, setFields] = useState<CardFields>(() => {
    if (initialResult) return fieldsFromResult(initialResult);
    if (records[0]?.result) return fieldsFromResult(records[0].result);
    return {
      collectionName: "Aegis Genesis",
      subtitle: "Multi-Wallet Execution",
      nativeSymbol: "ETH",
      netEth: 1.425,
      realizedEth: 0.95,
      unrealizedEth: 0.51,
      investedEth: 0.38,
      roiPct: 375.0,
      holding: 4,
      sold: 6,
    };
  });

  const ethUsd = nativeQuote(fields.nativeSymbol, ethPrice);

  // Custom background state
  const [bgDataUrl, setBgDataUrl] = useState<string | null>(() =>
    localStorage.getItem("pnl.cardBg"),
  );
  const [bgScale, setBgScale] = useState<number>(115);
  const [bgOffset, setBgOffset] = useState<{ x: number; y: number }>({
    x: 0,
    y: 0,
  });
  const [overlayOpacity, setOverlayOpacity] = useState<number>(72);
  const [dragging, setDragging] = useState(false);
  const dragStart = useRef<{ x: number; y: number; ox: number; oy: number }>({
    x: 0,
    y: 0,
    ox: 0,
    oy: 0,
  });
  const bgImgRef = useRef<HTMLImageElement | null>(null);
  const [bgVersion, setBgVersion] = useState(0);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  useEffect(() => {
    if (initialResult) {
      setFields(fieldsFromResult(initialResult));
      setSelectedRecordId("latest");
    }
  }, [initialResult]);

  useEffect(() => {
    if (!bgDataUrl) {
      bgImgRef.current = null;
      setBgVersion((v) => v + 1);
      return;
    }
    let cancelled = false;
    const img = new Image();
    img.onload = () => {
      if (cancelled) return;
      bgImgRef.current = img;
      setBgVersion((v) => v + 1);
    };
    img.src = bgDataUrl;
    return () => {
      cancelled = true;
    };
  }, [bgDataUrl]);

  const width = orientation === "landscape" ? 959 : 600;
  const height = orientation === "landscape" ? 600 : 959;

  const renderCardCanvas = useCallback(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const dpr = 2;
    canvas.width = width * dpr;
    canvas.height = height * dpr;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    ctx.save();
    ctx.scale(dpr, dpr);

    // 1. Base background
    const activeTheme = CARD_THEMES[cardTheme];
    const baseGrad = ctx.createLinearGradient(0, 0, width, height);
    baseGrad.addColorStop(0, activeTheme.stops[0]);
    baseGrad.addColorStop(0.5, activeTheme.stops[1]);
    baseGrad.addColorStop(1, activeTheme.stops[2]);
    ctx.fillStyle = baseGrad;
    ctx.fillRect(0, 0, width, height);

    // 2. Optional custom background image with scale & drag offset
    const img = bgImgRef.current;
    if (img && img.width > 0 && img.height > 0) {
      const coverScale = Math.max(width / img.width, height / img.height);
      const finalScale = coverScale * (bgScale / 100);
      const drawW = img.width * finalScale;
      const drawH = img.height * finalScale;
      const drawX = (width - drawW) / 2 + bgOffset.x;
      const drawY = (height - drawH) / 2 + bgOffset.y;
      ctx.drawImage(img, drawX, drawY, drawW, drawH);
    } else {
      // Subtle glow orbs when no custom image is set
      const glow = ctx.createRadialGradient(
        width * 0.8,
        height * 0.2,
        20,
        width * 0.8,
        height * 0.2,
        width * 0.65,
      );
      const isPos = fields.netEth >= 0;
      glow.addColorStop(
        0,
        cardTheme === "obsidian"
          ? isPos
            ? "rgba(34, 197, 94, 0.22)"
            : "rgba(239, 68, 68, 0.22)"
          : activeTheme.glow,
      );
      glow.addColorStop(1, "rgba(0, 0, 0, 0)");
      ctx.fillStyle = glow;
      ctx.fillRect(0, 0, width, height);
    }

    // 3. Dark vignette / overlay
    const alpha = Math.max(0.15, Math.min(0.95, overlayOpacity / 100));
    const overlayGrad = ctx.createLinearGradient(0, 0, 0, height);
    overlayGrad.addColorStop(0, `rgba(7, 9, 14, ${alpha * 0.75})`);
    overlayGrad.addColorStop(0.55, `rgba(7, 9, 14, ${alpha * 0.88})`);
    overlayGrad.addColorStop(1, `rgba(7, 9, 14, ${Math.min(0.98, alpha * 1.1)})`);
    ctx.fillStyle = overlayGrad;
    ctx.fillRect(0, 0, width, height);

    // Subtle outer frame border
    ctx.strokeStyle = "rgba(255, 255, 255, 0.12)";
    ctx.lineWidth = 2;
    drawRoundedRect(ctx, 16, 16, width - 32, height - 32, 24);
    ctx.stroke();

    const pad = orientation === "landscape" ? 52 : 44;
    const isPos = fields.netEth >= 0;
    const heroColor = isPos ? "#4ade80" : "#f87171";

    // 4. Header: Brand pill + Collection name
    ctx.fillStyle = "rgba(255, 255, 255, 0.08)";
    drawRoundedRect(ctx, pad, pad, 148, 34, 17);
    ctx.fill();
    ctx.fillStyle = "#e2e8f0";
    ctx.font = "600 13px 'JetBrains Mono', monospace";
    ctx.fillText("AEGIS · VELOX", pad + 18, pad + 22);

    if (ethUsd && ethUsd > 0) {
      const priceTag = `ETH $${ethUsd.toLocaleString(undefined, { maximumFractionDigits: 0 })}`;
      ctx.font = "500 13px 'JetBrains Mono', monospace";
      const tw = ctx.measureText(priceTag).width;
      ctx.fillStyle = "rgba(255, 255, 255, 0.07)";
      drawRoundedRect(ctx, width - pad - tw - 28, pad, tw + 28, 34, 17);
      ctx.fill();
      ctx.fillStyle = "#94a3b8";
      ctx.fillText(priceTag, width - pad - tw - 14, pad + 22);
    }

    // Collection title & subtitle
    const titleY = orientation === "landscape" ? pad + 86 : pad + 96;
    ctx.fillStyle = "#f8fafc";
    ctx.font =
      orientation === "landscape"
        ? "700 38px Inter, system-ui, sans-serif"
        : "700 34px Inter, system-ui, sans-serif";
    ctx.fillText(fields.collectionName || "Collection", pad, titleY);

    ctx.fillStyle = "#94a3b8";
    ctx.font = "500 16px 'JetBrains Mono', monospace";
    ctx.fillText(fields.subtitle || "", pad, titleY + 30);

    // 5. Hero Net PnL section
    const heroLabelY = orientation === "landscape" ? titleY + 88 : titleY + 110;
    ctx.fillStyle = "#94a3b8";
    ctx.font = "600 13px 'JetBrains Mono', monospace";
    ctx.fillText("TOTAL NET PNL", pad, heroLabelY);

    const heroValueY =
      orientation === "landscape" ? heroLabelY + 68 : heroLabelY + 66;
    const netText = `${fmtSignedEth(fields.netEth)} ${fields.nativeSymbol}`;
    ctx.fillStyle = heroColor;
    ctx.font =
      orientation === "landscape"
        ? "800 64px 'JetBrains Mono', monospace"
        : "800 54px 'JetBrains Mono', monospace";
    ctx.fillText(netText, pad, heroValueY);

    // ROI pill + USD subtitle
    const subHeroY = heroValueY + 36;
    let roiEndX = pad;
    if (fields.roiPct != null && Number.isFinite(fields.roiPct)) {
      const roiStr = `${fields.roiPct >= 0 ? "+" : ""}${fields.roiPct.toFixed(1)}% ROI`;
      ctx.font = "700 16px 'JetBrains Mono', monospace";
      const rw = ctx.measureText(roiStr).width + 28;
      ctx.fillStyle =
        fields.roiPct >= 0
          ? "rgba(74, 222, 128, 0.16)"
          : "rgba(248, 113, 113, 0.16)";
      drawRoundedRect(ctx, pad, subHeroY - 22, rw, 32, 10);
      ctx.fill();
      ctx.fillStyle = fields.roiPct >= 0 ? "#4ade80" : "#f87171";
      ctx.fillText(roiStr, pad + 14, subHeroY);
      roiEndX = pad + rw + 16;
    }

    if (ethUsd && ethUsd > 0) {
      ctx.fillStyle = "#cbd5e1";
      ctx.font = "600 20px 'JetBrains Mono', monospace";
      ctx.fillText(fmtUsd(fields.netEth, ethUsd), roiEndX, subHeroY);
    }

    // 6. Four stat boxes at the bottom
    const statItems = [
      {
        label: "REALIZED PNL",
        val: `${fmtSignedEth(fields.realizedEth)} ${fields.nativeSymbol}`,
        sub: ethUsd ? fmtUsd(fields.realizedEth, ethUsd) : "",
        color: fields.realizedEth >= 0 ? "#4ade80" : "#f87171",
      },
      {
        label: "UNREALIZED PNL",
        val: `${fmtSignedEth(fields.unrealizedEth)} ${fields.nativeSymbol}`,
        sub: ethUsd ? fmtUsd(fields.unrealizedEth, ethUsd) : "",
        color: fields.unrealizedEth >= 0 ? "#4ade80" : "#f87171",
      },
      {
        label: "TOTAL INVESTED",
        val: `${fields.investedEth.toFixed(4).replace(/0+$/, "").replace(/\.$/, "") || "0"} ${fields.nativeSymbol}`,
        sub: ethUsd ? fmtUsd(fields.investedEth, ethUsd) : "Spent + Gas",
        color: "#f8fafc",
      },
      {
        label: "POSITION",
        val: `${fields.holding} Held · ${fields.sold} Sold`,
        sub: "NFT Inventory",
        color: "#f8fafc",
      },
    ];

    if (orientation === "landscape") {
      const boxY = height - pad - 118;
      const gap = 16;
      const boxW = (width - pad * 2 - gap * 3) / 4;
      const boxH = 112;
      statItems.forEach((st, idx) => {
        const bx = pad + idx * (boxW + gap);
        ctx.fillStyle = "rgba(15, 23, 42, 0.72)";
        drawRoundedRect(ctx, bx, boxY, boxW, boxH, 16);
        ctx.fill();
        ctx.strokeStyle = "rgba(255, 255, 255, 0.09)";
        ctx.lineWidth = 1;
        ctx.stroke();

        ctx.fillStyle = "#94a3b8";
        ctx.font = "600 11px 'JetBrains Mono', monospace";
        ctx.fillText(st.label, bx + 18, boxY + 30);

        ctx.fillStyle = st.color;
        ctx.font = "700 20px 'JetBrains Mono', monospace";
        ctx.fillText(st.val, bx + 18, boxY + 64);

        if (st.sub) {
          ctx.fillStyle = "#64748b";
          ctx.font = "500 13px 'JetBrains Mono', monospace";
          ctx.fillText(st.sub, bx + 18, boxY + 90);
        }
      });
    } else {
      // Portrait: 2×2 grid at bottom
      const gap = 16;
      const boxW = (width - pad * 2 - gap) / 2;
      const boxH = 118;
      const startY = height - pad - boxH * 2 - gap;
      statItems.forEach((st, idx) => {
        const col = idx % 2;
        const row = Math.floor(idx / 2);
        const bx = pad + col * (boxW + gap);
        const by = startY + row * (boxH + gap);
        ctx.fillStyle = "rgba(15, 23, 42, 0.72)";
        drawRoundedRect(ctx, bx, by, boxW, boxH, 16);
        ctx.fill();
        ctx.strokeStyle = "rgba(255, 255, 255, 0.09)";
        ctx.lineWidth = 1;
        ctx.stroke();

        ctx.fillStyle = "#94a3b8";
        ctx.font = "600 11px 'JetBrains Mono', monospace";
        ctx.fillText(st.label, bx + 18, by + 32);

        ctx.fillStyle = st.color;
        ctx.font = "700 21px 'JetBrains Mono', monospace";
        ctx.fillText(st.val, bx + 18, by + 66);

        if (st.sub) {
          ctx.fillStyle = "#64748b";
          ctx.font = "500 13px 'JetBrains Mono', monospace";
          ctx.fillText(st.sub, bx + 18, by + 94);
        }
      });
    }

    ctx.restore();
  }, [
    width,
    height,
    bgScale,
    bgOffset,
    overlayOpacity,
    fields,
    orientation,
    ethUsd,
    cardTheme,
  ]);

  useEffect(() => {
    renderCardCanvas();
  }, [renderCardCanvas, bgVersion]);

  function onSelectRecord(val: string) {
    setSelectedRecordId(val);
    if (val === "latest" && initialResult) {
      setFields(fieldsFromResult(initialResult));
      return;
    }
    const found = records.find((r) => String(r.id) === val);
    if (found?.result) {
      setFields(fieldsFromResult(found.result));
    }
  }

  function onUploadBg(e: React.ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0];
    if (!file) return;
    const reader = new FileReader();
    reader.onload = () => {
      const url = String(reader.result || "");
      setBgDataUrl(url);
      setBgOffset({ x: 0, y: 0 });
      try {
        localStorage.setItem("pnl.cardBg", url);
      } catch {
        // Ignore storage quota errors for large images
      }
    };
    reader.readAsDataURL(file);
  }

  function clearBg() {
    setBgDataUrl(null);
    setBgOffset({ x: 0, y: 0 });
    localStorage.removeItem("pnl.cardBg");
    renderCardCanvas();
  }

  function downloadPng() {
    renderCardCanvas();
    const canvas = canvasRef.current;
    if (!canvas) return;
    const url = canvas.toDataURL("image/png");
    const a = document.createElement("a");
    const slug = (fields.collectionName || "pnl")
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-");
    a.href = url;
    a.download = `aegis-pnl-${slug}-${orientation}.png`;
    a.click();
  }

  function copyPngToClipboard() {
    renderCardCanvas();
    const canvas = canvasRef.current;
    if (!canvas) return;
    canvas.toBlob((blob) => {
      if (!blob) return;
      void navigator.clipboard
        .write([new ClipboardItem({ "image/png": blob })])
        .then(() => {
          setCopiedCard(true);
          setTimeout(() => setCopiedCard(false), 1800);
        })
        .catch(() => {
          // ignore if clipboard write unsupported
        });
    }, "image/png");
  }

  return (
    <div className="grid grid-cols-1 gap-6 xl:grid-cols-12">
      {/* Left controls */}
      <div className="space-y-4 xl:col-span-5">
        <div className="rounded-[14px] border border-line bg-card p-4 space-y-3">
          <div className="flex items-center justify-between">
            <div className="text-[13px] font-semibold">Card Source & Orientation</div>
            <button
              onClick={onReloadRecords}
              className="flex items-center gap-1 text-[11px] text-muted hover:text-fg"
            >
              <RefreshCw className="h-3 w-3" /> Refresh scans
            </button>
          </div>

          <div className="flex gap-2">
            <button
              onClick={() => setOrientation("landscape")}
              className={`flex-1 rounded-lg border px-3 py-2 text-[12px] font-semibold ${
                orientation === "landscape"
                  ? "border-accent bg-accent/15 text-fg"
                  : "border-line bg-bg text-muted"
              }`}
            >
              Landscape (959 × 600)
            </button>
            <button
              onClick={() => setOrientation("portrait")}
              className={`flex-1 rounded-lg border px-3 py-2 text-[12px] font-semibold ${
                orientation === "portrait"
                  ? "border-accent bg-accent/15 text-fg"
                  : "border-line bg-bg text-muted"
              }`}
            >
              Portrait (600 × 959)
            </button>
          </div>

          <label className="flex flex-col gap-1 text-[11px] text-muted">
            Populate from stored scan
            <select
              value={selectedRecordId}
              onChange={(e) => onSelectRecord(e.target.value)}
              className={selectCls}
            >
              {initialResult ? (
                <option value="latest">
                  Current scan ({shortAddress(initialResult.contract, 6)})
                </option>
              ) : null}
              <option value="custom">Custom / Manual values</option>
              {records.map((r) => (
                <option key={r.id} value={String(r.id)}>
                  {shortAddress(r.contract, 6)} · Net{" "}
                  {r.result.totals.net_eth ? formatEth(r.result.totals.net_eth) : "0"} {nativeUnit(r.result.native_symbol)} ·{" "}
                  {new Date(r.scanned_at).toLocaleDateString()}
                </option>
              ))}
            </select>
          </label>

          <div className="grid grid-cols-2 gap-2">
            <label className="flex flex-col gap-1 text-[11px] text-muted">
              Collection Title
              <input
                value={fields.collectionName}
                onChange={(e) =>
                  setFields({ ...fields, collectionName: e.target.value })
                }
                className={inputCls}
              />
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-muted">
              Subtitle
              <input
                value={fields.subtitle}
                onChange={(e) =>
                  setFields({ ...fields, subtitle: e.target.value })
                }
                className={inputCls}
              />
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-muted">
              Net PnL ({fields.nativeSymbol})
              <input
                type="number"
                step="0.001"
                value={fields.netEth}
                onChange={(e) =>
                  setFields({ ...fields, netEth: Number(e.target.value) || 0 })
                }
                className={`${inputCls} font-mono`}
              />
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-muted">
              ROI %
              <input
                type="number"
                step="0.1"
                value={fields.roiPct ?? ""}
                onChange={(e) =>
                  setFields({
                    ...fields,
                    roiPct:
                      e.target.value === "" ? null : Number(e.target.value),
                  })
                }
                className={`${inputCls} font-mono`}
              />
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-muted">
              Realized ({fields.nativeSymbol})
              <input
                type="number"
                step="0.001"
                value={fields.realizedEth}
                onChange={(e) =>
                  setFields({
                    ...fields,
                    realizedEth: Number(e.target.value) || 0,
                  })
                }
                className={`${inputCls} font-mono`}
              />
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-muted">
              Unrealized ({fields.nativeSymbol})
              <input
                type="number"
                step="0.001"
                value={fields.unrealizedEth}
                onChange={(e) =>
                  setFields({
                    ...fields,
                    unrealizedEth: Number(e.target.value) || 0,
                  })
                }
                className={`${inputCls} font-mono`}
              />
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-muted">
              Invested ({fields.nativeSymbol})
              <input
                type="number"
                step="0.001"
                value={fields.investedEth}
                onChange={(e) =>
                  setFields({
                    ...fields,
                    investedEth: Number(e.target.value) || 0,
                  })
                }
                className={`${inputCls} font-mono`}
              />
            </label>
            <div className="grid grid-cols-2 gap-1.5">
              <label className="flex flex-col gap-1 text-[11px] text-muted">
                Held
                <input
                  type="number"
                  value={fields.holding}
                  onChange={(e) =>
                    setFields({
                      ...fields,
                      holding: Number(e.target.value) || 0,
                    })
                  }
                  className={`${inputCls} font-mono`}
                />
              </label>
              <label className="flex flex-col gap-1 text-[11px] text-muted">
                Sold
                <input
                  type="number"
                  value={fields.sold}
                  onChange={(e) =>
                    setFields({ ...fields, sold: Number(e.target.value) || 0 })
                  }
                  className={`${inputCls} font-mono`}
                />
              </label>
            </div>
          </div>
        </div>

        {/* Custom Background Artwork controls */}
        <div className="rounded-[14px] border border-line bg-card p-4 space-y-3">
          <div className="flex items-center justify-between">
            <div className="text-[13px] font-semibold">Custom Background Image</div>
            {bgDataUrl ? (
              <button
                onClick={clearBg}
                className="text-[11px] text-danger hover:underline"
              >
                Remove image
              </button>
            ) : null}
          </div>
          <label className="flex cursor-pointer items-center justify-center gap-2 rounded-lg border border-dashed border-line bg-bg px-3 py-2.5 text-[12px] text-muted hover:border-accent hover:text-fg">
            <ImageIcon className="h-4 w-4" />
            <span>Upload background image (PNG / JPG / WebP)</span>
            <input
              type="file"
              accept="image/*"
              onChange={onUploadBg}
              className="hidden"
            />
          </label>
          <div className="grid grid-cols-2 gap-3">
            <label className="flex flex-col gap-1 text-[11px] text-muted">
              <span>Zoom ({bgScale}%)</span>
              <input
                type="range"
                min={60}
                max={240}
                value={bgScale}
                onChange={(e) => setBgScale(Number(e.target.value))}
              />
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-muted">
              <span>Dark Overlay ({overlayOpacity}%)</span>
              <input
                type="range"
                min={20}
                max={95}
                value={overlayOpacity}
                onChange={(e) => setOverlayOpacity(Number(e.target.value))}
              />
            </label>
          </div>
          <div className="text-[11px] text-muted">
            Tip: Drag directly on the card preview to reposition the background image.
          </div>

          <div className="pt-1">
            <div className="mb-1.5 text-[11px] text-muted">Card Color Theme</div>
            <div className="grid grid-cols-2 gap-1.5">
              {(Object.keys(CARD_THEMES) as CardThemeKey[]).map((key) => {
                const active = cardTheme === key;
                return (
                  <button
                    key={key}
                    onClick={() => setCardTheme(key)}
                    className={`rounded-lg border px-2.5 py-1.5 text-[11.5px] font-medium transition-colors ${
                      active
                        ? "border-accent bg-accent/15 text-fg"
                        : "border-line bg-bg text-muted hover:text-fg"
                    }`}
                  >
                    {CARD_THEMES[key].label}
                  </button>
                );
              })}
            </div>
          </div>
        </div>

        <div className="flex gap-2">
          <button
            onClick={downloadPng}
            className="flex flex-1 items-center justify-center gap-2 rounded-xl bg-fg px-4 py-3 text-[13px] font-semibold text-bg hover:opacity-90"
          >
            <Download className="h-4 w-4" />
            Download PNG ({width} × {height})
          </button>
          <button
            onClick={copyPngToClipboard}
            className="flex items-center justify-center gap-1.5 rounded-xl border border-line bg-card px-4 py-3 text-[13px] font-semibold text-fg hover:border-accent hover:text-accent"
            title="Copy PNG image directly to clipboard"
          >
            {copiedCard ? (
              <>
                <Check className="h-4 w-4 text-ok" />
                <span className="text-ok">Copied</span>
              </>
            ) : (
              <>
                <Copy className="h-4 w-4" />
                <span>Copy PNG</span>
              </>
            )}
          </button>
        </div>
      </div>

      {/* Right live canvas preview */}
      <div className="flex flex-col items-center justify-center rounded-[14px] border border-line bg-card p-4 xl:col-span-7">
        <div className="mb-2 flex w-full items-center justify-between text-[11px] text-muted">
          <span>
            Live Preview ({width} × {height}px) — drag canvas to pan background
          </span>
          {bgOffset.x !== 0 || bgOffset.y !== 0 ? (
            <button
              onClick={() => setBgOffset({ x: 0, y: 0 })}
              className="text-accent hover:underline"
            >
              Reset pan
            </button>
          ) : null}
        </div>
        <div className="flex w-full items-center justify-center overflow-hidden rounded-xl border border-line bg-bg p-3">
          <canvas
            ref={canvasRef}
            onPointerDown={(e) => {
              setDragging(true);
              dragStart.current = {
                x: e.clientX,
                y: e.clientY,
                ox: bgOffset.x,
                oy: bgOffset.y,
              };
            }}
            onPointerMove={(e) => {
              if (!dragging) return;
              const dx = e.clientX - dragStart.current.x;
              const dy = e.clientY - dragStart.current.y;
              setBgOffset({
                x: dragStart.current.ox + dx,
                y: dragStart.current.oy + dy,
              });
            }}
            onPointerUp={() => setDragging(false)}
            onPointerLeave={() => setDragging(false)}
            style={{
              maxWidth: "100%",
              maxHeight: orientation === "landscape" ? "440px" : "620px",
              aspectRatio: `${width} / ${height}`,
              cursor: bgDataUrl ? (dragging ? "grabbing" : "grab") : "default",
            }}
            className="rounded-lg shadow-lg"
          />
        </div>
      </div>
    </div>
  );
}

// ───────────────────────── Monthly PnL tab ─────────────────────────

function ymKey(ms: number): string {
  const d = new Date(ms);
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  return `${y}-${m}`;
}

function ymdKey(ms: number): string {
  const d = new Date(ms);
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}

function MonthlyPnlTab({
  unit,
  records,
  ethUsd,
  onOpenCard,
  onDeleteRecord,
}: {
  records: CollectionPnlRecordRow[];
  unit: string;
  ethUsd: number | null;
  onOpenCard: (res: CollectionPnlResult) => void;
  onDeleteRecord: (id: number) => void;
}) {
  const [month, setMonth] = useState<string>(() => ymKey(Date.now()));
  const [selectedDay, setSelectedDay] = useState<string | null>(null);
  const [query, setQuery] = useState("");

  function shiftMonth(delta: number) {
    const [yStr, mStr] = month.split("-");
    const d = new Date(Number(yStr), Number(mStr) - 1 + delta, 1);
    setMonth(ymKey(d.getTime()));
    setSelectedDay(null);
  }

  const monthRecords = useMemo(
    () => records.filter((r) => ymKey(r.scanned_at) === month),
    [records, month],
  );

  // Deduplicate latest scan per collection inside the selected month for monthly totals
  const latestPerCollectionInMonth = useMemo(() => {
    const map = new Map<string, CollectionPnlRecordRow>();
    for (const r of monthRecords) {
      const k = `${r.chain_id}:${r.contract.toLowerCase()}`;
      const prev = map.get(k);
      if (!prev || r.scanned_at > prev.scanned_at) {
        map.set(k, r);
      }
    }
    return Array.from(map.values());
  }, [monthRecords]);

  const summary = useMemo(() => {
    let net = 0;
    let realized = 0;
    let unrealized = 0;
    for (const r of latestPerCollectionInMonth) {
      net += parseEthNum(r.result.totals.net_eth);
      realized += parseEthNum(r.result.totals.realized_eth);
      unrealized += parseEthNum(r.result.totals.unrealized_eth);
    }
    return { net, realized, unrealized, count: monthRecords.length };
  }, [latestPerCollectionInMonth, monthRecords.length]);

  const daysInMonth = useMemo(() => {
    const [yStr, mStr] = month.split("-");
    const year = Number(yStr);
    const mIdx = Number(mStr) - 1;
    const totalDays = new Date(year, mIdx + 1, 0).getDate();
    // Deduplicate to the latest scan per (chain_id, contract) per day so
    // repeated auto-rescans do not inflate daily net PnL totals.
    const latestPerDayCollection = new Map<
      string,
      Map<string, CollectionPnlRecordRow>
    >();
    const scanCountByDay = new Map<string, number>();
    for (const r of monthRecords) {
      const dayKey = ymdKey(r.scanned_at);
      scanCountByDay.set(dayKey, (scanCountByDay.get(dayKey) ?? 0) + 1);
      let byCol = latestPerDayCollection.get(dayKey);
      if (!byCol) {
        byCol = new Map();
        latestPerDayCollection.set(dayKey, byCol);
      }
      const colKey = `${r.chain_id}:${r.contract.toLowerCase()}`;
      const prev = byCol.get(colKey);
      if (!prev || r.scanned_at > prev.scanned_at) {
        byCol.set(colKey, r);
      }
    }
    const list: Array<{ day: number; key: string; net: number; count: number }> =
      [];
    for (let d = 1; d <= totalDays; d++) {
      const key = `${month}-${String(d).padStart(2, "0")}`;
      const byCol = latestPerDayCollection.get(key);
      let net = 0;
      if (byCol) {
        for (const r of byCol.values()) {
          net += parseEthNum(r.result.totals.net_eth);
        }
      }
      list.push({ day: d, key, net, count: scanCountByDay.get(key) ?? 0 });
    }
    return list;
  }, [month, monthRecords]);

  const filteredTable = useMemo(() => {
    return monthRecords.filter((r) => {
      if (selectedDay && ymdKey(r.scanned_at) !== selectedDay) return false;
      if (query.trim()) {
        const q = query.trim().toLowerCase();
        if (!r.contract.toLowerCase().includes(q)) {
          return false;
        }
      }
      return true;
    });
  }, [monthRecords, selectedDay, query]);

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <button
            onClick={() => shiftMonth(-1)}
            className="rounded-lg border border-line bg-card p-2 hover:border-accent"
          >
            <ChevronLeft className="h-4 w-4" />
          </button>
          <div className="flex items-center gap-2 rounded-lg border border-line bg-card px-3 py-1.5 font-mono text-[13px] font-semibold">
            <Calendar className="h-4 w-4 text-accent" />
            {month}
          </div>
          <button
            onClick={() => shiftMonth(1)}
            className="rounded-lg border border-line bg-card p-2 hover:border-accent"
          >
            <ChevronRight className="h-4 w-4" />
          </button>
          <button
            onClick={() => {
              setMonth(ymKey(Date.now()));
              setSelectedDay(null);
            }}
            className="rounded-lg border border-line bg-card px-2.5 py-1.5 text-[12px] text-muted hover:text-fg"
          >
            This Month
          </button>
        </div>

        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Filter by collection name or 0x contract…"
          className={`${inputCls} min-w-[260px]`}
        />
      </div>

      {/* Monthly summary cards */}
      <div className="grid grid-cols-1 gap-4 md:grid-cols-4">
        <div className="rounded-[14px] border border-line bg-card p-4">
          <div className="text-[12px] text-muted">Monthly Net PnL</div>
          <div
            className={`mt-1 font-mono text-[20px] font-semibold ${
              summary.net >= 0 ? "text-ok" : "text-danger"
            }`}
          >
            {fmtSignedEth(summary.net)} {unit}
          </div>
          <div className="mt-0.5 text-[11px] text-muted">
            {fmtUsd(summary.net, ethUsd)} · {latestPerCollectionInMonth.length} collections
          </div>
        </div>
        <div className="rounded-[14px] border border-line bg-card p-4">
          <div className="text-[12px] text-muted">Monthly Realized</div>
          <div
            className={`mt-1 font-mono text-[20px] font-semibold ${
              summary.realized >= 0 ? "text-ok" : "text-danger"
            }`}
          >
            {fmtSignedEth(summary.realized)} {unit}
          </div>
          <div className="mt-0.5 text-[11px] text-muted">
            {fmtUsd(summary.realized, ethUsd)}
          </div>
        </div>
        <div className="rounded-[14px] border border-line bg-card p-4">
          <div className="text-[12px] text-muted">Monthly Unrealized</div>
          <div
            className={`mt-1 font-mono text-[20px] font-semibold ${
              summary.unrealized >= 0 ? "text-ok" : "text-danger"
            }`}
          >
            {fmtSignedEth(summary.unrealized)} {unit}
          </div>
          <div className="mt-0.5 text-[11px] text-muted">
            {fmtUsd(summary.unrealized, ethUsd)}
          </div>
        </div>
        <div className="rounded-[14px] border border-line bg-card p-4">
          <div className="text-[12px] text-muted">Recorded Scans</div>
          <div className="mt-1 font-mono text-[20px] font-semibold">
            {summary.count}
          </div>
          <div className="mt-0.5 text-[11px] text-muted">
            {selectedDay ? `Filtered: ${selectedDay}` : "Click a day below to filter"}
          </div>
        </div>
      </div>

      {/* Daily Calendar Grid */}
      <div className="rounded-[14px] border border-line bg-card p-4">
        <div className="mb-2.5 flex items-center justify-between">
          <div className="text-[12px] font-semibold">
            Daily Activity ({month})
          </div>
          {selectedDay ? (
            <button
              onClick={() => setSelectedDay(null)}
              className="text-[11px] text-accent hover:underline"
            >
              Clear day filter ({selectedDay})
            </button>
          ) : null}
        </div>
        <div className="grid grid-cols-7 gap-1.5 sm:grid-cols-10 md:grid-cols-11 lg:grid-cols-16">
          {daysInMonth.map((d) => {
            const active = selectedDay === d.key;
            const hasScans = d.count > 0;
            return (
              <button
                key={d.key}
                onClick={() =>
                  setSelectedDay(active ? null : d.key)
                }
                className={`flex flex-col items-start justify-between rounded-lg border p-2 text-left transition ${
                  active
                    ? "border-accent bg-accent/15"
                    : hasScans
                      ? d.net >= 0
                        ? "border-ok/40 bg-ok/10 hover:border-ok"
                        : "border-danger/40 bg-danger/10 hover:border-danger"
                      : "border-line/60 bg-bg/40 text-muted hover:border-line"
                }`}
              >
                <span className="font-mono text-[10px] text-muted">
                  D{d.day}
                </span>
                <span
                  className={`mt-1 font-mono text-[11px] font-semibold ${
                    !hasScans
                      ? "text-muted/40"
                      : d.net >= 0
                        ? "text-ok"
                        : "text-danger"
                  }`}
                >
                  {hasScans ? fmtSignedEth(d.net) : "—"}
                </span>
              </button>
            );
          })}
        </div>
      </div>

      {/* Monthly records table */}
      <div className="rounded-[14px] border border-line bg-card">
        <div className="border-b border-line px-4 py-2.5 text-[12px] font-semibold">
          Scans ({filteredTable.length})
        </div>
        {filteredTable.length === 0 ? (
          <div className="px-4 py-6 text-center text-[13px] text-muted">
            No Collection PnL scans recorded for this period.
          </div>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full text-[13px]">
              <thead>
                <tr className="border-b border-line/60 text-left text-[11px] uppercase tracking-wide text-muted">
                  <th className="px-4 py-2">Date</th>
                  <th className="px-2 py-2">Collection</th>
                  <th className="px-2 py-2 text-right">Wallets</th>
                  <th className="px-2 py-2 text-right">Realized</th>
                  <th className="px-2 py-2 text-right">Unrealized</th>
                  <th className="px-2 py-2 text-right">Net PnL</th>
                  <th className="px-2 py-2 text-right">USD</th>
                  <th className="px-4 py-2 text-right">Actions</th>
                </tr>
              </thead>
              <tbody>
                {filteredTable.map((r) => {
                  const t = r.result.totals;
                  const net = parseEthNum(t.net_eth);
                  return (
                    <tr
                      key={r.id}
                      className="border-b border-line/40 last:border-0 hover:bg-line/20"
                    >
                      <td className="whitespace-nowrap px-4 py-2 font-mono text-[11px] text-muted">
                        {fmtTime(r.scanned_at)}
                      </td>
                      <td className="px-2 py-2">
                        <div className="font-medium">
                          {shortAddress(r.contract, 6)}
                        </div>
                        <div className="font-mono text-[10px] text-muted">
                          {r.contract}
                        </div>
                      </td>
                      <td className="px-2 py-2 text-right font-mono">
                        {t.wallets}
                      </td>
                      <td
                        className={`px-2 py-2 text-right font-mono ${flowClass(
                          t.realized_eth ?? "0",
                        )}`}
                      >
                        {t.realized_eth ? formatEth(t.realized_eth) : "0"}
                      </td>
                      <td
                        className={`px-2 py-2 text-right font-mono ${flowClass(
                          t.unrealized_eth ?? "0",
                        )}`}
                      >
                        {t.unrealized_eth ? formatEth(t.unrealized_eth) : "n/a"}
                      </td>
                      <td
                        className={`px-2 py-2 text-right font-mono font-semibold ${
                          net >= 0 ? "text-ok" : "text-danger"
                        }`}
                      >
                        {t.net_eth ? formatEth(t.net_eth) : "0"}
                      </td>
                      <td className="px-2 py-2 text-right font-mono text-[12px] text-muted">
                        {fmtUsd(net, ethUsd)}
                      </td>
                      <td className="px-4 py-2 text-right">
                        <div className="inline-flex items-center gap-1.5">
                          <button
                            onClick={() => onOpenCard(r.result)}
                            className="rounded border border-line px-2 py-1 text-[11px] hover:border-accent hover:text-accent"
                          >
                            Card
                          </button>
                          <button
                            onClick={() => onDeleteRecord(r.id)}
                            className="rounded border border-line p-1 text-muted hover:border-danger hover:text-danger"
                            title="Delete scan record"
                          >
                            <Trash2 className="h-3.5 w-3.5" />
                          </button>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </div>
  );
}

// ───────────────────────── Lifetime PnL tab ─────────────────────────

function LifetimePnlTab({
  unit,
  records,
  ethUsd,
  onOpenCard,
  onDeleteRecord,
}: {
  records: CollectionPnlRecordRow[];
  unit: string;
  ethUsd: number | null;
  onOpenCard: (res: CollectionPnlResult) => void;
  onDeleteRecord: (id: number) => void;
}) {
  // Latest scan per (chain_id, contract) represents the current lifetime snapshot of that collection
  const latestPerCollection = useMemo(() => {
    const map = new Map<string, CollectionPnlRecordRow>();
    for (const r of records) {
      const key = `${r.chain_id}:${r.contract.toLowerCase()}`;
      const existing = map.get(key);
      if (!existing || r.scanned_at > existing.scanned_at) {
        map.set(key, r);
      }
    }
    return Array.from(map.values()).sort(
      (a, b) =>
        parseEthNum(b.result.totals.net_eth) -
        parseEthNum(a.result.totals.net_eth),
    );
  }, [records]);

  const totals = useMemo(() => {
    let net = 0;
    let realized = 0;
    let unrealized = 0;
    let invested = 0;
    let held = 0;
    let sold = 0;
    for (const r of latestPerCollection) {
      const t = r.result.totals;
      net += parseEthNum(t.net_eth);
      realized += parseEthNum(t.realized_eth);
      unrealized += parseEthNum(t.unrealized_eth);
      invested += parseEthNum(t.spent_eth) + parseEthNum(t.gas_eth);
      held += t.balance;
      sold += t.sold;
    }
    return { net, realized, unrealized, invested, held, sold };
  }, [latestPerCollection]);

  return (
    <div className="space-y-4">
      <div className="grid grid-cols-1 gap-4 md:grid-cols-4">
        <div className="rounded-[14px] border border-line bg-card p-4">
          <div className="flex items-center gap-1.5 text-[12px] text-muted">
            <InfinityIcon className="h-3.5 w-3.5 text-accent" />
            Lifetime Net PnL
          </div>
          <div
            className={`mt-1 font-mono text-[22px] font-semibold ${
              totals.net >= 0 ? "text-ok" : "text-danger"
            }`}
          >
            {fmtSignedEth(totals.net)} {unit}
          </div>
          <div className="mt-0.5 text-[11px] text-muted">
            {fmtUsd(totals.net, ethUsd)} across {latestPerCollection.length} collections
          </div>
        </div>
        <div className="rounded-[14px] border border-line bg-card p-4">
          <div className="text-[12px] text-muted">Lifetime Realized</div>
          <div
            className={`mt-1 font-mono text-[20px] font-semibold ${
              totals.realized >= 0 ? "text-ok" : "text-danger"
            }`}
          >
            {fmtSignedEth(totals.realized)} {unit}
          </div>
          <div className="mt-0.5 text-[11px] text-muted">
            {fmtUsd(totals.realized, ethUsd)} · {totals.sold} NFTs sold
          </div>
        </div>
        <div className="rounded-[14px] border border-line bg-card p-4">
          <div className="text-[12px] text-muted">Lifetime Unrealized</div>
          <div
            className={`mt-1 font-mono text-[20px] font-semibold ${
              totals.unrealized >= 0 ? "text-ok" : "text-danger"
            }`}
          >
            {fmtSignedEth(totals.unrealized)} {unit}
          </div>
          <div className="mt-0.5 text-[11px] text-muted">
            {fmtUsd(totals.unrealized, ethUsd)} · {totals.held} NFTs held
          </div>
        </div>
        <div className="rounded-[14px] border border-line bg-card p-4">
          <div className="text-[12px] text-muted">Total Capital Deployed</div>
          <div className="mt-1 font-mono text-[20px] font-semibold">
            {totals.invested.toFixed(4)} {unit}
          </div>
          <div className="mt-0.5 text-[11px] text-muted">
            {fmtUsd(totals.invested, ethUsd)} (Spent + Gas)
          </div>
        </div>
      </div>

      <div className="rounded-[14px] border border-line bg-card">
        <div className="border-b border-line px-4 py-2.5 text-[12px] font-semibold">
          Collections Breakdown (Latest Snapshot per Collection · {latestPerCollection.length})
        </div>
        {latestPerCollection.length === 0 ? (
          <div className="px-4 py-6 text-center text-[13px] text-muted">
            Run a Collection PnL scan to build your lifetime leaderboard.
          </div>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full text-[13px]">
              <thead>
                <tr className="border-b border-line/60 text-left text-[11px] uppercase tracking-wide text-muted">
                  <th className="px-4 py-2">Collection</th>
                  <th className="px-2 py-2 text-right">Last Scan</th>
                  <th className="px-2 py-2 text-right">Held / Sold</th>
                  <th className="px-2 py-2 text-right">Realized</th>
                  <th className="px-2 py-2 text-right">Unrealized</th>
                  <th className="px-2 py-2 text-right">Net PnL</th>
                  <th className="px-2 py-2 text-right">USD</th>
                  <th className="px-4 py-2 text-right">Actions</th>
                </tr>
              </thead>
              <tbody>
                {latestPerCollection.map((r) => {
                  const t = r.result.totals;
                  const net = parseEthNum(t.net_eth);
                  const held = t.balance;
                  const sold = t.sold;
                  return (
                    <tr
                      key={r.id}
                      className="border-b border-line/40 last:border-0 hover:bg-line/20"
                    >
                      <td className="px-4 py-2">
                        <div className="font-medium">
                          {shortAddress(r.contract, 6)}
                        </div>
                        <div className="font-mono text-[10px] text-muted">
                          {r.contract}
                        </div>
                      </td>
                      <td className="px-2 py-2 text-right font-mono text-[11px] text-muted">
                        {new Date(r.scanned_at).toLocaleDateString()}
                      </td>
                      <td className="px-2 py-2 text-right font-mono">
                        {held} / {sold}
                      </td>
                      <td
                        className={`px-2 py-2 text-right font-mono ${flowClass(
                          t.realized_eth ?? "0",
                        )}`}
                      >
                        {t.realized_eth ? formatEth(t.realized_eth) : "0"}
                      </td>
                      <td
                        className={`px-2 py-2 text-right font-mono ${flowClass(
                          t.unrealized_eth ?? "0",
                        )}`}
                      >
                        {t.unrealized_eth ? formatEth(t.unrealized_eth) : "n/a"}
                      </td>
                      <td
                        className={`px-2 py-2 text-right font-mono font-semibold ${
                          net >= 0 ? "text-ok" : "text-danger"
                        }`}
                      >
                        {t.net_eth ? formatEth(t.net_eth) : "0"}
                      </td>
                      <td className="px-2 py-2 text-right font-mono text-[12px] text-muted">
                        {fmtUsd(net, ethUsd)}
                      </td>
                      <td className="px-4 py-2 text-right">
                        <div className="inline-flex items-center gap-1.5">
                          <button
                            onClick={() => onOpenCard(r.result)}
                            className="rounded border border-line px-2 py-1 text-[11px] hover:border-accent hover:text-accent"
                          >
                            Card
                          </button>
                          <button
                            onClick={() => onDeleteRecord(r.id)}
                            className="rounded border border-line p-1 text-muted hover:border-danger hover:text-danger"
                            title="Delete scan"
                          >
                            <Trash2 className="h-3.5 w-3.5" />
                          </button>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </div>
  );
}

// ───────────────────────── page ─────────────────────────

export function PnlPage() {
  const [searchParams, setSearchParams] = useSearchParams();
  const [tab, setTab] = useState<PnlTab>(() => {
    const param = searchParams.get("tab");
    if (
      param === "collection" ||
      param === "card" ||
      param === "monthly" ||
      param === "lifetime" ||
      param === "portfolio"
    ) {
      return param;
    }
    const saved = localStorage.getItem("pnl.tab");
    if (
      saved === "card" ||
      saved === "monthly" ||
      saved === "lifetime" ||
      saved === "portfolio"
    ) {
      return saved;
    }
    return "collection";
  });

  useEffect(() => {
    const param = searchParams.get("tab");
    if (
      param === "collection" ||
      param === "card" ||
      param === "monthly" ||
      param === "lifetime" ||
      param === "portfolio"
    ) {
      setTab(param);
      localStorage.setItem("pnl.tab", param);
    }
  }, [searchParams]);

  const [records, setRecords] = useState<CollectionPnlRecordRow[]>([]);
  const [cardTarget, setCardTarget] = useState<CollectionPnlResult | null>(null);
  const [quote, setQuote] = useState<EthUsdtQuote | null>(null);
  const [loadingQuote, setLoadingQuote] = useState(false);

  const loadRecords = useCallback(async () => {
    try {
      const rows = await ipc<CollectionPnlRecordRow[]>("collection_pnl_records", {
        limit: 1000,
        includeLatest: true,
      });
      setRecords(rows);
    } catch {
      // ignore
    }
  }, []);

  const loadQuote = useCallback(async (probe = false) => {
    setLoadingQuote(true);
    try {
      const q = await ipc<EthUsdtQuote>("eth_usdt_quote", { probe });
      setQuote(q);
    } catch {
      // ignore if offline or no CMC key
    } finally {
      setLoadingQuote(false);
    }
  }, []);

  useEffect(() => {
    void loadRecords();
    void loadQuote(false);
  }, [loadRecords, loadQuote]);

  function switchTab(t: PnlTab) {
    setTab(t);
    localStorage.setItem("pnl.tab", t);
    setSearchParams({ tab: t }, { replace: true });
    if (t === "monthly" || t === "lifetime" || t === "card") {
      void loadRecords();
    }
  }

  function handleOpenCard(res: CollectionPnlResult) {
    setCardTarget(res);
    switchTab("card");
  }

  async function handleDeleteRecord(id: number) {
    try {
      await ipc("collection_pnl_delete", { id });
      await loadRecords();
    } catch {
      // ignore
    }
  }

  const tabCls = (on: boolean) =>
    `rounded-lg px-3 py-1.5 text-[13px] font-semibold transition ${
      on ? "bg-fg text-bg" : "text-muted hover:text-fg"
    }`;

  const ethUsd = quote?.price ?? null;
  const [preferredUnit, setPreferredUnit] = useState("ETH");
  const units = useMemo(
    () => [...new Set(records.map((row) => nativeUnit(row.result.native_symbol)))].sort(),
    [records],
  );
  const unit = units.includes(preferredUnit) ? preferredUnit : units[0] ?? "ETH";
  const unitRecords = useMemo(() => recordsForUnit(records, unit), [records, unit]);

  return (
    <div className="p-6">
      <PageHeader
        suite="Portfolio"
        title="PnL"
        subtitle="Collection PnL (Seaport pricing), Shareable PnL Card, Monthly & Lifetime analytics, plus Wallet net flow."
        action={
          <button
            onClick={() => void loadQuote(true)}
            disabled={loadingQuote}
            className="flex items-center gap-1.5 rounded-lg border border-line bg-card px-3 py-1.5 font-mono text-[12px] text-muted hover:border-accent hover:text-fg"
            title="Refresh ETH/USDT spot quote (CoinMarketCap / Coinbase fallback)"
          >
            <RefreshCw
              className={`h-3.5 w-3.5 ${loadingQuote ? "animate-spin" : ""}`}
            />
            {ethUsd
              ? `ETH $${ethUsd.toLocaleString(undefined, { maximumFractionDigits: 2 })} (${quote?.source})`
              : "ETH/USD quote"}
          </button>
        }
      />
      <div className="mb-4 flex flex-wrap w-fit gap-1 rounded-xl border border-line bg-card p-1">
        <button
          className={tabCls(tab === "collection")}
          onClick={() => switchTab("collection")}
        >
          Collection PnL
        </button>
        <button
          className={tabCls(tab === "card")}
          onClick={() => switchTab("card")}
        >
          PnL Card
        </button>
        <button
          className={tabCls(tab === "monthly")}
          onClick={() => switchTab("monthly")}
        >
          Monthly PnL
        </button>
        <button
          className={tabCls(tab === "lifetime")}
          onClick={() => switchTab("lifetime")}
        >
          Lifetime PnL
        </button>
        <button
          className={tabCls(tab === "portfolio")}
          onClick={() => switchTab("portfolio")}
        >
          Wallet Flow
        </button>
      </div>
      {(tab === "monthly" || tab === "lifetime") && units.length > 0 && (
        <label className="mb-4 flex items-center gap-3 text-[13px] text-muted">
          Native currency
          <select
            className="rounded-lg border border-line bg-card px-3 py-1.5 text-fg"
            value={unit}
            onChange={(e) => setPreferredUnit(e.target.value)}
          >
            {units.map((symbol) => <option key={symbol}>{symbol}</option>)}
          </select>
          {units.length > 1 && "Totals and rankings show only the selected currency."}
        </label>
      )}
      {tab === "collection" ? (
        <CollectionTab onOpenCard={handleOpenCard} ethUsd={ethUsd} />
      ) : tab === "card" ? (
        <PnlCardTab
          records={records}
          initialResult={cardTarget}
          ethUsd={ethUsd}
          onReloadRecords={() => void loadRecords()}
        />
      ) : tab === "monthly" ? (
        <MonthlyPnlTab
          unit={unit}
          records={unitRecords}
          ethUsd={nativeQuote(unit, ethUsd)}
          onOpenCard={handleOpenCard}
          onDeleteRecord={(id) => void handleDeleteRecord(id)}
        />
      ) : tab === "lifetime" ? (
        <LifetimePnlTab
          unit={unit}
          records={unitRecords}
          ethUsd={nativeQuote(unit, ethUsd)}
          onOpenCard={handleOpenCard}
          onDeleteRecord={(id) => void handleDeleteRecord(id)}
        />
      ) : (
        <PortfolioTab />
      )}
    </div>
  );
}
