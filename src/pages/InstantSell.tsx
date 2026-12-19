import { latestApproval } from "../lib/saleTasks";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { requestQuote as requestPlan } from "../lib/swapQuote";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  CheckSquare,
  ExternalLink,
  Loader2,
  RefreshCw,
  ShieldCheck,
  Square,
  X,
  Zap,
} from "lucide-react";
import { ipc } from "../lib/ipc";
import type {
  ChainRow,
  InstantSellItemResult,
  InstantSellPlan,
  InstantSellSubmitResult,
  MintTaskRow,
  NftItem,
} from "../lib/types";
import {
  ConfirmDialog,
  EmptyState,
  PageHeader,
  StatusDot,
  pushToast,
  type StatusTone,
} from "../components/ui";
import { cn, shortAddress } from "../lib/utils";
import {
  filterWalletsByGroup,
  groupNameMap,
  useWalletStore,
} from "../store/app";

type GroupFilter = number | "all" | "ungrouped";
type ConfirmKind = "approve" | "submit" | null;

const CANCELLABLE = new Set(["pending", "draft"]);

function statusTone(status: string): { tone: StatusTone; pulse: boolean } {
  if (status === "confirmed") return { tone: "ok", pulse: false };
  if (status === "failed" || status === "canceled" || status === "cancelled")
    return { tone: "danger", pulse: false };
  if (status === "signing" || status === "broadcasting")
    return { tone: "info", pulse: true };
  if (status === "pending") return { tone: "info", pulse: false };
  return { tone: "idle", pulse: false };
}

function nftLabel(n: NftItem): string {
  return n.name?.trim() || `#${n.token_id}`;
}

export function InstantSellPage() {
  const { wallets, groups, load: loadWallets } = useWalletStore();
  const [chains, setChains] = useState<ChainRow[]>([]);
  const [items, setItems] = useState<NftItem[]>([]);
  const [sellTasks, setSellTasks] = useState<MintTaskRow[]>([]);
  const [approvalTasks, setApprovalTasks] = useState<MintTaskRow[]>([]);
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [walletGroupFilter, setWalletGroupFilter] = useState<GroupFilter>("all");
  const [walletFilter, setWalletFilter] = useState("");
  const [chainFilter, setChainFilter] = useState("");
  const [contractFilter, setContractFilter] = useState("");
  const [query, setQuery] = useState("");
  const [minPrice, setMinPrice] = useState("");
  const [plan, setPlan] = useState<InstantSellPlan | null>(null);
  const [results, setResults] = useState<InstantSellItemResult[]>([]);
  const [confirm, setConfirm] = useState<ConfirmKind>(null);
  const [loading, setLoading] = useState(true);
  const [preparing, setPreparing] = useState(false);
  const planRevision = useRef(0);
  useEffect(() => () => { planRevision.current++; }, []);

  function invalidatePlan() {
    planRevision.current++;
    setPreparing(false);
    setPlan(null);
    setConfirm(null);
  }

  const [approving, setApproving] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [broken, setBroken] = useState<Set<number>>(new Set());

  const groupNames = useMemo(() => groupNameMap(groups), [groups]);
  const formWallets = useMemo(
    () => filterWalletsByGroup(wallets, walletGroupFilter),
    [wallets, walletGroupFilter],
  );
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
      setErr(null);
      const [c, nfts, sells, approvals] = await Promise.all([
        ipc<ChainRow[]>("chain_list"),
        ipc<NftItem[]>("gallery_list", {}),
        ipc<MintTaskRow[]>("instant_sell_list"),
        ipc<MintTaskRow[]>("approval_list"),
      ]);
      setChains(c);
      setItems(nfts.filter((n) => n.wallet_id != null));
      setSellTasks(sells);
      setApprovalTasks(approvals);
      await loadWallets();
    } catch (e) {
      setErr(String(e));
    } finally {
      setLoading(false);
    }
  }, [loadWallets]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    let alive = true;
    const t = setInterval(() => {
      void Promise.all([
        ipc<MintTaskRow[]>("instant_sell_list"),
        ipc<MintTaskRow[]>("approval_list"),
      ])
        .then(([sells, approvals]) => {
          if (alive) {
            setSellTasks(sells);
            setApprovalTasks(approvals);
          }
        })
        .catch(() => {});
    }, 4000);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, []);

  const collectionsInCache = useMemo(() => {
    const m = new Map<string, { contract: string; slug: string | null; count: number }>();
    for (const n of items) {
      if (chainFilter && n.chain_id !== Number(chainFilter)) continue;
      const key = n.contract.toLowerCase();
      const cur = m.get(key);
      if (cur) {
        cur.count += 1;
        if (!cur.slug && n.collection_slug) cur.slug = n.collection_slug;
      } else {
        m.set(key, {
          contract: n.contract,
          slug: n.collection_slug ?? null,
          count: 1,
        });
      }
    }
    return [...m.values()];
  }, [items, chainFilter]);

  const formWalletIds = useMemo(
    () => new Set(formWallets.map((w) => w.id)),
    [formWallets],
  );

  useEffect(() => {
    if (walletFilter && !formWalletIds.has(Number(walletFilter))) {
      setWalletFilter("");
    }
  }, [walletFilter, formWalletIds]);

  const filtered = useMemo(() => {
    let out = items;
    if (walletFilter) {
      const id = Number(walletFilter);
      out = out.filter((n) => n.wallet_id === id);
    } else if (walletGroupFilter !== "all") {
      out = out.filter((n) => n.wallet_id != null && formWalletIds.has(n.wallet_id));
    }
    if (chainFilter) {
      const cid = Number(chainFilter);
      out = out.filter((n) => n.chain_id === cid);
    }
    if (contractFilter) {
      const cf = contractFilter.toLowerCase();
      out = out.filter((n) => n.contract.toLowerCase() === cf);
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
  }, [items, walletFilter, walletGroupFilter, formWalletIds, chainFilter, contractFilter, query]);

  const chainsWithItems = useMemo(() => {
    const ids = new Set(items.map((n) => n.chain_id));
    return chains.filter((c) => ids.has(c.chain_id));
  }, [items, chains]);

  function toggle(id: number) {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
    invalidatePlan();
    setResults([]);
  }

  function selectAllVisible() {
    if (filtered.length === 0) return;
    const first = filtered[0];
    const sameCollection = filtered.filter(
      (n) =>
        n.chain_id === first.chain_id &&
        n.contract.toLowerCase() === first.contract.toLowerCase(),
    );
    setSelected(new Set(sameCollection.map((n) => n.id)));
    invalidatePlan();
    setResults([]);
  }

  async function preparePlan() {
    if (selected.size === 0) {
      setErr("Select at least one NFT from a collection.");
      return;
    }
    setResults([]);
    setPlan(null);
    await requestPlan(
      planRevision,
      () => ipc<InstantSellPlan>("instant_sell_prepare", {
          itemIds: [...selected],
          minPrice: minPrice.trim() || null,
        }),
      setPlan,
      setErr,
      setPreparing,
    );
  }

  async function queueApprovals() {
    if (!plan) return;
    setConfirm(null);
    setApproving(true);
    setErr(null);
    try {
      const rows = await ipc<MintTaskRow[]>("instant_sell_approve", {
        preview: plan.sales,
        itemIds: [...selected],
        minPrice: minPrice.trim() || null,
      });
      setApprovalTasks(await ipc<MintTaskRow[]>("approval_list"));
      pushToast(`Queued ${rows.length} operator approval(s).`, "ok");
    } catch (e) {
      setErr(String(e));
    } finally {
      setApproving(false);
    }
  }

  async function submitSales() {
    if (!plan) return;
    setConfirm(null);
    setSubmitting(true);
    setErr(null);
    try {
      const res = await ipc<InstantSellSubmitResult>("instant_sell_submit", {
        preview: plan.sales,
        itemIds: [...selected],
        minPrice: minPrice.trim() || null,
        rpcEndpoints: null,
      });
      invalidatePlan();
      setSelected(new Set());
      setResults(res.results);
      setSellTasks(await ipc<MintTaskRow[]>("instant_sell_list"));
      if (res.failed === 0) {
        pushToast(`Queued ${res.queued} instant sell transaction(s).`, "ok");
      } else {
        pushToast(
          `Queued ${res.queued} instant sell(s), ${res.failed} failed.`,
          "warn",
        );
      }
    } catch (e) {
      setErr(String(e));
    } finally {
      setSubmitting(false);
    }
  }

  async function cancelTask(id: number) {
    try {
      await ipc("mint_cancel", { id });
      setSellTasks(await ipc<MintTaskRow[]>("instant_sell_list"));
    } catch (e) {
      setErr(String(e));
    }
  }

  async function retryTask(id: number) {
    try {
      await ipc("mint_retry", { id });
      setSellTasks(await ipc<MintTaskRow[]>("instant_sell_list"));
    } catch (e) {
      setErr(String(e));
    }
  }

  const planApprovals = useMemo(
    () => plan?.approvals.map((approval) => ({
      approval,
      task: latestApproval(approvalTasks, approval),
    })) ?? [],
    [plan, approvalTasks],
  );
  const approvalsReady = planApprovals.every(({ task }) => task?.status === "confirmed");

  return (
    <div className="p-6">
      <PageHeader
        suite="Portfolio"
        title="Instant Sell"
        subtitle="Hit active OpenSea collection offers across wallets via Seaport 1.6 fulfillAdvancedOrder"
        action={
          <button
            onClick={() => void load()}
            className="inline-flex items-center gap-1.5 rounded-lg border border-line bg-card px-3 py-2 text-[13px] text-fg hover:border-muted/40"
          >
            <RefreshCw className="h-3.5 w-3.5" />
            Refresh
          </button>
        }
      />

      <div className="mb-4 flex flex-wrap gap-2">
        <select
          value={walletGroupFilter}
          onChange={(e) => {
            const v = e.target.value;
            setWalletGroupFilter(
              v === "all" || v === "ungrouped" ? v : Number(v),
            );
          }}
          className="rounded-lg border border-line bg-bg px-3 py-2 text-[13px] outline-none focus:border-accent"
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
          value={walletFilter}
          onChange={(e) => setWalletFilter(e.target.value)}
          className="rounded-lg border border-line bg-bg px-3 py-2 text-[13px] outline-none focus:border-accent"
        >
          <option value="">All wallets</option>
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
          value={chainFilter}
          onChange={(e) => {
            setChainFilter(e.target.value);
            setContractFilter("");
          }}
          className="rounded-lg border border-line bg-bg px-3 py-2 text-[13px] outline-none focus:border-accent"
        >
          <option value="">All chains</option>
          {chainsWithItems.map((c) => (
            <option key={c.id} value={c.chain_id}>
              {c.name}
            </option>
          ))}
        </select>
        <select
          value={contractFilter}
          onChange={(e) => setContractFilter(e.target.value)}
          className="rounded-lg border border-line bg-bg px-3 py-2 text-[13px] outline-none focus:border-accent"
        >
          <option value="">All collections</option>
          {collectionsInCache.map((c) => (
            <option key={c.contract} value={c.contract}>
              {c.slug
                ? `${c.slug} (${c.count})`
                : `${shortAddress(c.contract, 6)} (${c.count})`}
            </option>
          ))}
        </select>
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Search name / token id / contract"
          className="min-w-48 flex-1 rounded-lg border border-line bg-bg px-3 py-2 text-[13px] outline-none placeholder:text-muted focus:border-accent"
        />
        <button
          onClick={selectAllVisible}
          disabled={filtered.length === 0}
          className="rounded-lg border border-line bg-card px-3 py-2 text-[13px] text-fg hover:border-muted/40 disabled:opacity-50"
        >
          Select collection shown
        </button>
      </div>

      {err ? <div className="mb-3 text-[12px] text-danger">{err}</div> : null}

      <div className="mb-4 rounded-[14px] border border-line bg-card p-4">
        <div className="flex flex-wrap items-end gap-3">
          <label className="w-56">
            <span className="mb-1 block font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
              Minimum offer price (optional)
            </span>
            <input
              value={minPrice}
              onChange={(e) => {
                setMinPrice(e.target.value);
                invalidatePlan();
              }}
              placeholder="0.00 (accept any active bid)"
              spellCheck={false}
              className="w-full rounded-lg border border-line bg-bg px-3 py-2 font-mono text-[13px] outline-none focus:border-accent"
            />
          </label>
          <div className="flex flex-wrap items-center gap-2 pb-0.5">
            <span className="text-[12px] text-muted">
              {selected.size} NFT(s) selected
            </span>
            <button
              onClick={() => void preparePlan()}
              disabled={preparing || selected.size === 0}
              className="inline-flex items-center gap-1.5 rounded-lg border border-line bg-bg px-3 py-2 text-[13px] font-medium text-fg hover:border-muted/40 disabled:opacity-50"
            >
              {preparing ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Zap className="h-3.5 w-3.5 text-accent" />
              )}
              Fetch Offers &amp; Plan
            </button>
            {plan && plan.approvals.length > 0 && !approvalsReady ? (
              <button
                onClick={() => setConfirm("approve")}
                disabled={approving}
                className="inline-flex items-center gap-1.5 rounded-lg bg-warn px-3 py-2 text-[13px] font-medium text-black hover:opacity-90 disabled:opacity-50"
              >
                {approving ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <ShieldCheck className="h-3.5 w-3.5" />
                )}
                Approve Operator ({plan.approvals.length})
              </button>
            ) : null}
            <button
              onClick={() => setConfirm("submit")}
              disabled={
                submitting ||
                !plan ||
                plan.sales.length === 0 ||
                !approvalsReady
              }
              className="inline-flex items-center gap-1.5 rounded-lg bg-accent px-3 py-2 text-[13px] font-medium text-white hover:opacity-90 disabled:opacity-50"
            >
              {submitting ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Zap className="h-3.5 w-3.5" />
              )}
              Instant Sell ({plan?.sales.length ?? 0})
            </button>
            {selected.size > 0 ? (
              <button
                onClick={() => {
                  setSelected(new Set());
                  invalidatePlan();
                  setResults([]);
                }}
                className="rounded-lg border border-line px-3 py-2 text-[13px] text-muted hover:text-fg"
              >
                Clear
              </button>
            ) : null}
          </div>
        </div>

        {plan ? (
          <div className="mt-4 space-y-3 border-t border-line pt-3">
            <div className="grid grid-cols-2 gap-3 md:grid-cols-5">
              <div className="rounded-lg border border-line bg-bg p-2.5">
                <div className="font-mono text-[10px] uppercase text-muted">
                  Collection
                </div>
                <div className="mt-0.5 truncate text-[13px] font-medium text-fg">
                  {plan.collection.name} ({plan.collection.slug})
                </div>
              </div>
              <div className="rounded-lg border border-line bg-bg p-2.5">
                <div className="font-mono text-[10px] uppercase text-muted">
                  Active Bids
                </div>
                <div className="mt-0.5 font-mono text-[13px] font-medium text-fg">
                  {plan.offers.length} offer(s) ·{" "}
                  {plan.offers.reduce((a, o) => a + o.remaining_quantity, 0)} depth
                </div>
              </div>
              <div className="rounded-lg border border-line bg-bg p-2.5">
                <div className="font-mono text-[10px] uppercase text-muted">
                  Total Gross
                </div>
                <div className="mt-0.5 font-mono text-[13px] text-fg">
                  {plan.total_gross_display}
                </div>
              </div>
              <div className="rounded-lg border border-line bg-bg p-2.5">
                <div className="font-mono text-[10px] uppercase text-muted">
                  Total Fees
                </div>
                <div className="mt-0.5 font-mono text-[13px] text-muted">
                  {plan.total_fee_display}
                </div>
              </div>
              <div className="rounded-lg border border-line bg-bg p-2.5">
                <div className="font-mono text-[10px] uppercase text-muted">
                  Total Net Payout
                </div>
                <div className="mt-0.5 font-mono text-[13px] font-semibold text-ok">
                  {plan.total_net_display}
                </div>
              </div>
            </div>

            {planApprovals.length > 0 && (
              <div className="space-y-1 text-[12px]" aria-live="polite">
                {planApprovals.map(({ approval, task }) => (
                  <div key={approval.wallet_id + approval.data}>
                    Wallet #{approval.wallet_id} · Approval {task ? "#" + task.id + " · " + task.status : "required"}
                    {task?.error && task.status !== "confirmed" && (
                      <div className="break-words text-danger">{task.error}</div>
                    )}
                  </div>
                ))}
              </div>
            )}
            {plan.sales.length > 0 ? (
              <div className="overflow-hidden rounded-lg border border-line bg-bg">
                <div className="border-b border-line px-3 py-1.5 font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
                  Planned Offer Ladder ({plan.sales.length} sale(s))
                  <span className="ml-2 normal-case">
                    {plan.collection.currency.symbol} · {plan.collection.currency.address}
                  </span>
                </div>
                <div className="divide-y divide-line">
                  {plan.sales.map((s) => (
                    <div
                      key={s.item_id}
                      className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-[12px]"
                    >
                      <div className="flex items-center gap-2">
                        <span className="font-mono font-medium text-fg">
                          #{s.token_id}
                        </span>
                        <span className="text-muted">
                          {s.label} ({shortAddress(s.address)})
                        </span>
                      </div>
                      <div className="flex items-center gap-3 font-mono text-[11.5px]">
                        <span className="text-muted">
                          bid {shortAddress(s.offer_hash, 4)}
                        </span>
                        <span className="text-muted">
                          {/^(0x)0{64}$/i.test(s.fulfiller_conduit_key)
                            ? "Seaport direct"
                            : "OpenSea conduit"}
                        </span>
                        <span className="text-muted">
                          gross {s.gross_display} {s.currency_symbol}
                        </span>
                        <span className="font-semibold text-ok">
                          net {s.net_display} {s.currency_symbol}
                        </span>
                      </div>
                    </div>
                  ))}
                </div>
              </div>
            ) : (
              <div className="text-[12px] text-warn">
                No active collection-wide offers matched your selected NFTs and
                minimum price filter.
              </div>
            )}

            {plan.skipped.length > 0 ? (
              <div className="text-[11.5px] text-warn">
                Skipped {plan.skipped.length} NFT(s):{" "}
                {plan.skipped
                  .map((s) => `#${s.token_id} (${s.reason})`)
                  .join(", ")}
              </div>
            ) : null}
          </div>
        ) : null}

        {results.length > 0 ? (
          <div className="mt-3 space-y-1 border-t border-line pt-3 text-[12px]">
            {results.map((r) => (
              <div
                key={r.item_id}
                className="flex items-center justify-between font-mono text-[11.5px]"
              >
                <span>
                  #{r.token_id} ({shortAddress(r.address)}) → {r.net_display}
                </span>
                <span className={r.ok ? "text-ok" : "text-danger"}>
                  {r.ok ? `queued task #${r.task_id}` : r.error}
                </span>
              </div>
            ))}
          </div>
        ) : null}
      </div>

      {loading ? (
        <div className="rounded-[14px] border border-line bg-card p-6 text-[13px] text-muted">
          Loading cached NFTs...
        </div>
      ) : filtered.length === 0 ? (
        <div className="rounded-[14px] border border-line bg-card">
          <EmptyState
            title="No cached NFTs"
            description="Scan or sync your wallet holdings from NFT Checker first."
          />
        </div>
      ) : (
        <div className="grid grid-cols-2 gap-3 md:grid-cols-3 xl:grid-cols-4 2xl:grid-cols-5">
          {filtered.map((n) => {
            const on = selected.has(n.id);
            const w = n.wallet_id != null ? walletMap.get(n.wallet_id) : null;
            return (
              <button
                key={n.id}
                type="button"
                onClick={() => toggle(n.id)}
                className={cn(
                  "group relative overflow-hidden rounded-[14px] border bg-card text-left transition",
                  on
                    ? "border-accent ring-1 ring-accent/40"
                    : "border-line hover:border-muted/40",
                )}
              >
                <div className="relative aspect-square bg-line/40">
                  {n.image && !broken.has(n.id) ? (
                    <img
                      src={n.image}
                      alt={nftLabel(n)}
                      loading="lazy"
                      className="h-full w-full object-cover"
                      onError={() =>
                        setBroken((prev) => {
                          const next = new Set(prev);
                          next.add(n.id);
                          return next;
                        })
                      }
                    />
                  ) : (
                    <div className="flex h-full items-center justify-center font-mono text-[11px] text-muted">
                      no image
                    </div>
                  )}
                  <span className="absolute left-2 top-2 rounded-md bg-black/60 p-1 text-white">
                    {on ? (
                      <CheckSquare className="h-4 w-4" />
                    ) : (
                      <Square className="h-4 w-4" />
                    )}
                  </span>
                </div>
                <div className="p-2.5">
                  <div className="truncate text-[13px] text-fg">
                    {nftLabel(n)}
                  </div>
                  <div className="mt-0.5 flex items-center justify-between gap-2 font-mono text-[10.5px] text-muted">
                    <span className="truncate">
                      {chainMap.get(n.chain_id)?.name ?? `chain ${n.chain_id}`}
                    </span>
                    <span className="shrink-0">#{n.token_id}</span>
                  </div>
                  <div className="mt-1 truncate text-[10.5px] text-muted">
                    {w ? w.label : `wallet #${n.wallet_id}`}
                  </div>
                </div>
              </button>
            );
          })}
        </div>
      )}

      <div className="mt-6">
        <div className="mb-2 flex items-center justify-between">
          <h2 className="text-[13px] font-medium text-fg">
            Instant sell queue
          </h2>
          <span className="font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
            {sellTasks.length} task(s) · live poll 4s
          </span>
        </div>
        {sellTasks.length === 0 ? (
          <div className="rounded-[14px] border border-line bg-card p-4 text-[12px] text-muted">
            No instant sell transactions queued yet.
          </div>
        ) : (
          <div className="divide-y divide-line overflow-hidden rounded-[14px] border border-line bg-card">
            {sellTasks.map((t) => {
              const st = statusTone(t.status);
              const w = t.wallet_id != null ? walletMap.get(t.wallet_id) : null;
              const chain = chainMap.get(t.chain_id);
              const cancellable = CANCELLABLE.has(t.status);
              return (
                <div
                  key={t.id}
                  className="flex flex-wrap items-center gap-3 px-4 py-2.5 text-[12px]"
                >
                  <div className="w-10 shrink-0 font-mono text-[11px] text-muted">
                    #{t.id}
                  </div>
                  <div className="min-w-40 flex-1">
                    <div className="truncate font-mono text-[12px]">
                      Seaport {shortAddress(t.contract, 6)}
                    </div>
                    <div className="truncate text-[10.5px] text-muted">
                      {w ? w.label : t.wallet_id != null ? `#${t.wallet_id}` : "—"}
                      {chain ? ` · ${chain.name}` : ""}
                    </div>
                  </div>
                  <div className="flex min-w-0 flex-col gap-0.5 font-mono text-[11.5px]">
                    <div className="flex items-center gap-1.5">
                      <StatusDot tone={st.tone} pulse={st.pulse} />
                      <span
                        className={cn(
                          "min-w-0 truncate",
                          st.tone === "danger" ? "text-danger" : "",
                        )}
                      >
                        {t.status}
                      </span>
                      {t.tx_hash ? (
                        <button
                          type="button"
                          title={t.tx_hash}
                          onClick={() => {
                            const base = (chain?.explorer ?? "")
                              .trim()
                              .replace(/\/+$/, "");
                            if (base && t.tx_hash)
                              void openUrl(`${base}/tx/${t.tx_hash}`);
                          }}
                          className="inline-flex shrink-0 items-center text-muted transition hover:text-fg"
                        >
                          <ExternalLink className="h-3.5 w-3.5" />
                        </button>
                      ) : null}
                    </div>
                    {t.error && t.status !== "confirmed" ? (
                      <span
                        className="max-w-72 truncate text-[10px] text-danger/80"
                        title={t.error}
                      >
                        {t.error}
                      </span>
                    ) : null}
                  </div>
                  <div className="ml-auto flex shrink-0 items-center gap-1">
                    {cancellable ? (
                      <button
                        onClick={() => void cancelTask(t.id)}
                        className="rounded p-1 text-muted hover:bg-line hover:text-danger"
                        title="Cancel"
                      >
                        <X className="h-4 w-4" />
                      </button>
                    ) : null}
                    {t.status === "failed" ||
                    t.status === "canceled" ||
                    t.status === "cancelled" ? (
                      <button
                        onClick={() => void retryTask(t.id)}
                        className="rounded border border-warn/40 px-1.5 py-0.5 text-[10px] text-warn hover:bg-warn/20"
                      >
                        retry
                      </button>
                    ) : null}
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </div>

      <ConfirmDialog
        open={confirm === "approve"}
        title="Approve Seaport conduit operator"
        body={
          <>
            Queue <span className="font-mono">setApprovalForAll</span> for{" "}
            {plan?.approvals.length ?? 0} wallet(s) on{" "}
            <span className="font-mono text-fg">
              {plan?.collection.name ?? "collection"}
            </span>
            ?
          </>
        }
        confirmLabel="Queue approvals"
        busy={approving}
        onConfirm={() => void queueApprovals()}
        onClose={() => setConfirm(null)}
      />

      <ConfirmDialog
        open={confirm === "submit"}
        title="Execute Instant Sell"
        body={
          <>
            Fulfill {plan?.sales.length ?? 0} collection offer(s) on{" "}
            <span className="font-mono text-fg">
              {plan?.collection.name ?? "collection"}
            </span>{" "}
            for an estimated net payout of{" "}
            <span className="font-mono text-ok">
              {plan?.total_net_display ?? "—"}
            </span>
            ?
          </>
        }
        confirmLabel="Execute Instant Sell"
        busy={submitting}
        onConfirm={() => void submitSales()}
        onClose={() => setConfirm(null)}
      />
    </div>
  );
}
