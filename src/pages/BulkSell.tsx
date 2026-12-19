import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { requestQuote as requestPlan } from "../lib/swapQuote";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  CheckSquare,
  ExternalLink,
  Loader2,
  RefreshCw,
  Square,
  Tag,
  X,
} from "lucide-react";
import { ipc } from "../lib/ipc";
import type {
  ChainRow,
  ListingPlan,
  ListingSubmitResult,
  MintTaskRow,
  NftItem,
  PlannedWallet,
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
const DURATIONS = [1, 3, 7, 30, 90];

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

function formatTime(sec: number): string {
  return new Date(sec * 1000).toLocaleString();
}

function priceLooksValid(value: string): boolean {
  const s = value.trim();
  return /^\d*\.?\d+$/.test(s) && Number(s) > 0;
}

export function BulkSellPage() {
  const { wallets, groups, load: loadWallets } = useWalletStore();
  const [chains, setChains] = useState<ChainRow[]>([]);
  const [items, setItems] = useState<NftItem[]>([]);
  const [approvalTasks, setApprovalTasks] = useState<MintTaskRow[]>([]);
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [walletGroupFilter, setWalletGroupFilter] = useState<GroupFilter>("all");
  const [walletFilter, setWalletFilter] = useState("");
  const [chainFilter, setChainFilter] = useState("");
  const [query, setQuery] = useState("");
  const [price, setPrice] = useState("");
  const [durationDays, setDurationDays] = useState(30);
  const [plan, setPlan] = useState<ListingPlan | null>(null);
  const [results, setResults] = useState<ListingSubmitResult[]>([]);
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
      const [c, nfts] = await Promise.all([
        ipc<ChainRow[]>("chain_list"),
        ipc<NftItem[]>("gallery_list", {}),
      ]);
      setChains(c);
      setItems(nfts.filter((n) => n.wallet_id != null));
      await loadWallets();
      setApprovalTasks(await ipc<MintTaskRow[]>("approval_list"));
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
      void ipc<MintTaskRow[]>("approval_list")
        .then((rows) => {
          if (alive) setApprovalTasks(rows);
        })
        .catch(() => {});
    }, 4000);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, []);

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
    const q = query.trim().toLowerCase();
    if (q) {
      out = out.filter(
        (n) =>
          (n.name || "").toLowerCase().includes(q) ||
          n.token_id.toLowerCase().includes(q) ||
          n.contract.toLowerCase().includes(q),
      );
    }
    return out;
  }, [items, walletFilter, walletGroupFilter, formWalletIds, chainFilter, query]);

  const chainsWithItems = useMemo(() => {
    const ids = new Set(items.map((n) => n.chain_id));
    return chains.filter((c) => ids.has(c.chain_id));
  }, [items, chains]);

  const selectedItems = useMemo(
    () => items.filter((n) => selected.has(n.id)),
    [items, selected],
  );

  const planApprovalTasks = useMemo(() => {
    if (!plan) return [];
    const chainIds = new Set(plan.wallets.map((w) => w.chain_id));
    return approvalTasks.filter(
      (t) =>
        t.kind === "approval" &&
        chainIds.has(t.chain_id) &&
        t.contract.toLowerCase() === plan.collection.contract.toLowerCase(),
    );
  }, [approvalTasks, plan]);

  function approvalState(wallet: PlannedWallet): {
    label: string;
    tone: StatusTone;
    ready: boolean;
  } {
    if (wallet.approvals.length === 0)
      return { label: "No approval needed", tone: "ok", ready: true };
    const planned = new Set(
      wallet.approvals.map((a) => a.data.toLowerCase()),
    );
    const tasks = planApprovalTasks.filter(
      (t) =>
        t.wallet_id === wallet.wallet_id &&
        planned.has((t.calldata ?? "").toLowerCase()),
    );
    if (tasks.length === 0)
      return { label: "Approval required", tone: "warn", ready: false };
    if (
      [...planned].every((data) =>
        tasks.some(
          (t) =>
            (t.calldata ?? "").toLowerCase() === data &&
            t.status === "confirmed",
        ),
      )
    )
      return { label: "Approved", tone: "ok", ready: true };
    const active = tasks.find(
      (t) =>
        t.status === "pending" ||
        t.status === "signing" ||
        t.status === "broadcasting",
    );
    if (active) {
      return {
        label: `Approval ${active.status}`,
        tone: "info",
        ready: false,
      };
    }
    if (
      tasks.some(
        (t) =>
          t.status === "failed" ||
          t.status === "canceled" ||
          t.status === "cancelled",
      )
    )
      return { label: "Approval failed", tone: "danger", ready: false };
    return {
      label: `Approval ${tasks[0]?.status ?? "pending"}`,
      tone: "info",
      ready: false,
    };
  }

  const approvalsReady =
    plan != null && plan.wallets.every((w) => approvalState(w).ready);
  const orderCount =
    plan?.wallets.reduce((n, w) => n + w.orders.length, 0) ?? 0;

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
    // Listing batches operate on one collection at a time — scope selection to
    // the first visible collection (matching InstantSell behavior).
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

  async function prepare() {
    if (selected.size === 0) {
      setErr("Select at least one NFT.");
      return;
    }
    if (!priceLooksValid(price)) {
      setErr("Enter a price greater than zero.");
      return;
    }
    setResults([]);
    setPlan(null);
    await requestPlan(
      planRevision,
      () => ipc<ListingPlan>("listing_prepare", {
          itemIds: [...selected],
          price: price.trim(),
          durationDays,
        }),
      setPlan,
      setErr,
      setPreparing,
    );
  }

  async function approve() {
    setConfirm(null);
    setApproving(true);
    setErr(null);
    try {
      const rows = await ipc<MintTaskRow[]>("listing_approve", {
        itemIds: [...selected],
        price: price.trim(),
        durationDays,
      });
      setApprovalTasks(await ipc<MintTaskRow[]>("approval_list"));
      pushToast(
        rows.length === 0
          ? "No approvals were needed."
          : `Queued ${rows.length} collection approval(s).`,
        "ok",
      );
    } catch (e) {
      setErr(String(e));
    } finally {
      setApproving(false);
    }
  }

  async function submit() {
    setConfirm(null);
    setSubmitting(true);
    setErr(null);
    try {
      const rows = await ipc<ListingSubmitResult[]>("listing_submit", {
        itemIds: [...selected],
        price: price.trim(),
        durationDays,
      });
      setResults(rows);
      const ok = rows.filter((r) => !r.error).length;
      pushToast(
        `Submitted ${ok}/${rows.length} listing(s).`,
        ok === rows.length ? "ok" : "warn",
      );
      invalidatePlan();
      setSelected(new Set());
    } catch (e) {
      setErr(String(e));
    } finally {
      setSubmitting(false);
    }
  }

  async function cancelApproval(id: number) {
    try {
      await ipc("mint_cancel", { id });
      setApprovalTasks(await ipc<MintTaskRow[]>("approval_list"));
    } catch (e) {
      setErr(String(e));
    }
  }

  async function retryApproval(id: number) {
    try {
      await ipc("mint_retry", { id });
      setApprovalTasks(await ipc<MintTaskRow[]>("approval_list"));
    } catch (e) {
      setErr(String(e));
    }
  }

  return (
    <div className="p-6">
      <PageHeader
        suite="Portfolio"
        title="Bulk Sell"
        subtitle="Sign Seaport listings for cached NFTs; approvals use the durable task engine"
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
          onChange={(e) => setChainFilter(e.target.value)}
          className="rounded-lg border border-line bg-bg px-3 py-2 text-[13px] outline-none focus:border-accent"
        >
          <option value="">All chains</option>
          {chainsWithItems.map((c) => (
            <option key={c.id} value={c.chain_id}>
              {c.name}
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
          Select all shown
        </button>
      </div>

      {err ? <div className="mb-3 text-[12px] text-danger">{err}</div> : null}

      <div className="mb-4 rounded-[14px] border border-line bg-card p-4">
        <div className="flex flex-wrap items-end gap-3">
          <label className="min-w-48">
            <span className="mb-1 block font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
              Price per item
            </span>
            <input
              value={price}
              onChange={(e) => {
                setPrice(e.target.value);
                invalidatePlan();
              }}
              placeholder="0.05"
              inputMode="decimal"
              spellCheck={false}
              className={cn(
                "w-full rounded-lg border bg-bg px-3 py-2 font-mono text-[13px] outline-none focus:border-accent",
                price && !priceLooksValid(price) ? "border-danger/60" : "border-line",
              )}
            />
          </label>
          <label>
            <span className="mb-1 block font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
              Duration
            </span>
            <select
              value={durationDays}
              onChange={(e) => {
                setDurationDays(Number(e.target.value));
                invalidatePlan();
              }}
              className="rounded-lg border border-line bg-bg px-3 py-2 text-[13px] outline-none focus:border-accent"
            >
              {DURATIONS.map((d) => (
                <option key={d} value={d}>
                  {d} day{d === 1 ? "" : "s"}
                </option>
              ))}
            </select>
          </label>
          <div className="flex items-center gap-2 pb-0.5">
            <span className="text-[12px] text-muted">
              {selected.size} selected
            </span>
            <button
              onClick={() => void prepare()}
              disabled={preparing || selected.size === 0 || !priceLooksValid(price)}
              className="inline-flex items-center gap-1.5 rounded-lg bg-accent px-3 py-2 text-[13px] font-medium text-white hover:opacity-90 disabled:opacity-50"
            >
              {preparing ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Tag className="h-3.5 w-3.5" />
              )}
              Prepare listings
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
        {selected.size > 0 ? (
          <div className="mt-2 text-[11px] text-muted">
            {selectedItems
              .slice(0, 3)
              .map((n) => nftLabel(n))
              .join(", ")}
            {selectedItems.length > 3
              ? ` +${selectedItems.length - 3} more`
              : ""}
          </div>
        ) : null}
      </div>

      {plan ? (
        <div className="mb-6 rounded-[14px] border border-accent/30 bg-card">
          <div className="flex flex-wrap items-start justify-between gap-3 border-b border-line px-4 py-3">
            <div>
              <div className="text-[14px] font-medium text-fg">
                {plan.collection.name}
              </div>
              <div className="mt-0.5 font-mono text-[10.5px] text-muted">
                {plan.collection.slug} / {plan.collection.chain} /{" "}
                {shortAddress(plan.collection.contract, 6)}
              </div>
            </div>
            <div className="text-right">
              <div className="text-[14px] font-medium text-fg">
                {plan.price_display}
              </div>
              <div className="font-mono text-[10.5px] text-muted">
                {plan.duration_days}d / ends {formatTime(plan.end_time)}
              </div>
            </div>
          </div>

          <div className="flex flex-wrap gap-2 border-b border-line px-4 py-2 text-[11px] text-muted">
            <span>{orderCount} listing(s)</span>
            <span>/</span>
            <span>
              fees{" "}
              {plan.collection.fees.length === 0
                ? "none"
                : plan.collection.fees
                    .map((f) => `${f.percent}%`)
                    .join(" + ")}
            </span>
            <span>/</span>
            <span>{plan.collection.currency.symbol}</span>
          </div>

          <div className="divide-y divide-line">
            {plan.wallets.map((wallet) => {
              const state = approvalState(wallet);
              return (
                <div key={wallet.wallet_id} className="px-4 py-3">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-[12.5px] font-medium text-fg">
                      {wallet.label}
                    </span>
                    <span className="font-mono text-[10.5px] text-muted">
                      {shortAddress(wallet.address, 6)}
                    </span>
                    <span className="ml-auto inline-flex items-center gap-1.5 font-mono text-[10.5px]">
                      <StatusDot tone={state.tone} />
                      <span
                        className={cn(
                          state.tone === "danger"
                            ? "text-danger"
                            : state.tone === "warn"
                              ? "text-warn"
                              : "text-muted",
                        )}
                      >
                        {state.label}
                      </span>
                    </span>
                  </div>
                  {wallet.approvals.length > 0 ? (
                    <div className="mt-2 flex flex-wrap items-center gap-2 rounded-lg border border-warn/30 bg-warn/5 px-3 py-2">
                      <span className="text-[11px] text-warn">
                        setApprovalForAll is required before OpenSea can list
                        this wallet's tokens.
                      </span>
                      <button
                        onClick={() => setConfirm("approve")}
                        disabled={approving}
                        className="ml-auto inline-flex items-center gap-1 rounded-md border border-warn/40 px-2 py-1 text-[11px] text-warn hover:bg-warn/10 disabled:opacity-50"
                      >
                        {approving ? (
                          <Loader2 className="h-3 w-3 animate-spin" />
                        ) : null}
                        Queue approval
                      </button>
                    </div>
                  ) : null}
                  <div className="mt-2 space-y-1">
                    {wallet.orders.map((order) => (
                      <div
                        key={`${order.contract}:${order.token_id}`}
                        className="flex flex-wrap items-center gap-2 rounded-lg border border-line bg-bg/40 px-3 py-1.5 font-mono text-[11px]"
                      >
                        <span className="text-fg">#{order.token_id}</span>
                        <span className="text-muted">
                          gross {order.price_display}{" "}
                          {plan.collection.currency.symbol}
                        </span>
                        <span className="text-muted">
                          fee {order.fee_display}{" "}
                          {plan.collection.currency.symbol}
                        </span>
                        <span className="text-ok">
                          net {order.net_display}{" "}
                          {plan.collection.currency.symbol}
                        </span>
                        <span className="ml-auto text-muted">
                          {order.fee_recipients.length > 0
                            ? `${order.fee_recipients.length} fee recipient(s)`
                            : "no fees"}
                        </span>
                      </div>
                    ))}
                  </div>
                </div>
              );
            })}
          </div>

          <div className="flex flex-wrap items-center gap-2 border-t border-line px-4 py-3">
            <button
              onClick={() => void prepare()}
              disabled={preparing}
              className="inline-flex items-center gap-1.5 rounded-lg border border-line px-3 py-2 text-[12px] text-muted hover:text-fg disabled:opacity-50"
            >
              {preparing ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <RefreshCw className="h-3.5 w-3.5" />
              )}
              Refresh plan
            </button>
            <button
              onClick={() => setConfirm("submit")}
              disabled={!approvalsReady || submitting}
              className="ml-auto inline-flex items-center gap-1.5 rounded-lg bg-accent px-3 py-2 text-[13px] font-medium text-white hover:opacity-90 disabled:opacity-50"
            >
              {submitting ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Tag className="h-3.5 w-3.5" />
              )}
              Sign &amp; list
            </button>
          </div>
        </div>
      ) : null}

      {results.length > 0 ? (
        <div className="mb-6">
          <h2 className="mb-2 text-[13px] font-medium text-fg">Listing results</h2>
          <div className="divide-y divide-line overflow-hidden rounded-[14px] border border-line bg-card">
            {results.map((r, i) => (
              <div
                key={`${r.wallet_id}:${r.contract}:${r.token_id}:${i}`}
                className="flex flex-wrap items-center gap-2 px-4 py-2 font-mono text-[11px]"
              >
                <span className="text-fg">#{r.token_id}</span>
                <span className="text-muted">
                  {shortAddress(r.address, 5)}
                </span>
                {r.order_hash ? (
                  <span className="min-w-0 flex-1 truncate text-ok" title={r.order_hash}>
                    {r.order_hash}
                  </span>
                ) : (
                  <span className="min-w-0 flex-1 truncate text-danger" title={r.error ?? ""}>
                    {r.error ?? "no order hash"}
                  </span>
                )}
              </div>
            ))}
          </div>
        </div>
      ) : null}

      <div className="mt-6">
        <div className="mb-2 flex items-center justify-between">
          <h2 className="text-[13px] font-medium text-fg">Approval queue</h2>
          <span className="font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
            {approvalTasks.length} task(s) / live poll 4s
          </span>
        </div>
        {approvalTasks.length === 0 ? (
          <div className="rounded-[14px] border border-line bg-card p-4 text-[12px] text-muted">
            No collection approvals queued.
          </div>
        ) : (
          <div className="divide-y divide-line overflow-hidden rounded-[14px] border border-line bg-card">
            {approvalTasks.map((t) => {
              const st = statusTone(t.status);
              const chain = chainMap.get(t.chain_id);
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
                      {shortAddress(t.contract, 6)}
                    </div>
                    <div className="truncate text-[10.5px] text-muted">
                      {t.wallet_id != null
                        ? walletMap.get(t.wallet_id)?.label ?? `#${t.wallet_id}`
                        : "-"}
                      {chain ? ` / ${chain.name}` : ""}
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
                    {CANCELLABLE.has(t.status) ? (
                      <button
                        onClick={() => void cancelApproval(t.id)}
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
                        onClick={() => void retryApproval(t.id)}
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

      {loading ? (
        <div className="mt-4 rounded-[14px] border border-line bg-card p-6 text-[13px] text-muted">
          Loading cached NFTs...
        </div>
      ) : filtered.length === 0 ? (
        <div className="mt-4 rounded-[14px] border border-line bg-card">
          <EmptyState
            title="No cached NFTs"
            description="Run an NFT Checker scan from a wallet first, then come back to list."
          />
        </div>
      ) : (
        <div className="mt-4 grid grid-cols-2 gap-3 md:grid-cols-3 xl:grid-cols-4 2xl:grid-cols-5">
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
                  <div className="truncate text-[13px] text-fg">{nftLabel(n)}</div>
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

      <ConfirmDialog
        open={confirm !== null}
        title={confirm === "approve" ? "Queue collection approval" : "Sign listings"}
        body={
          confirm === "approve" ? (
            <>
              Queue setApprovalForAll for{" "}
              <span className="font-mono text-fg">
                {plan?.collection.name ?? "the collection"}
              </span>
              ? This is an on-chain transaction per wallet.
            </>
          ) : (
            <>
              Sign {orderCount} Seaport listing(s) for{" "}
              <span className="font-mono text-fg">{plan?.price_display}</span>{" "}
              each? Signing is off-chain; the orders become fillable once
              submitted to OpenSea.
            </>
          )
        }
        confirmLabel={confirm === "approve" ? "Queue approval" : "Sign & list"}
        busy={approving || submitting}
        onConfirm={() => {
          if (confirm === "approve") void approve();
          else if (confirm === "submit") void submit();
        }}
        onClose={() => setConfirm(null)}
      />
    </div>
  );
}
