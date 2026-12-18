import { useCallback, useEffect, useMemo, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  CheckSquare,
  ExternalLink,
  Loader2,
  RefreshCw,
  Send,
  Square,
  X,
} from "lucide-react";
import { ipc } from "../lib/ipc";
import { isAddress } from "../lib/abi";
import type { ChainRow, MintTaskRow, NftItem } from "../lib/types";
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

/** `safeTransferFrom` calldata (ERC-721 0x42842e0e or ERC-1155 0xf242432a) → destination + token id + amount. */
function transferParts(calldata?: string | null): {
  to: string | null;
  tokenId: string | null;
  amount: string | null;
  standard: "ERC-721" | "ERC-1155" | null;
} {
  if (!calldata || calldata.length < 202)
    return { to: null, tokenId: null, amount: null, standard: null };
  const body = calldata.slice(2);
  const sel = body.slice(0, 8).toLowerCase();
  if (sel !== "42842e0e" && sel !== "f242432a") {
    return { to: null, tokenId: null, amount: null, standard: null };
  }
  const to = `0x${body.slice(96, 136)}`;
  const tokenHex = body.slice(136, 200);
  let tokenId: string | null = null;
  try {
    tokenId = BigInt(`0x${tokenHex}`).toString();
  } catch {
    tokenId = null;
  }
  let amount: string | null = "1";
  if (sel === "f242432a" && body.length >= 264) {
    try {
      amount = BigInt(`0x${body.slice(200, 264)}`).toString();
    } catch {
      amount = "1";
    }
  }
  return {
    to,
    tokenId,
    amount,
    standard: sel === "f242432a" ? "ERC-1155" : "ERC-721",
  };
}

function nftLabel(n: NftItem): string {
  return n.name?.trim() || `#${n.token_id}`;
}

export function TransferPage() {
  const { wallets, groups, load: loadWallets } = useWalletStore();
  const [chains, setChains] = useState<ChainRow[]>([]);
  const [items, setItems] = useState<NftItem[]>([]);
  const [tasks, setTasks] = useState<MintTaskRow[]>([]);
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [amounts, setAmounts] = useState<Record<number, number>>({});
  const [to, setTo] = useState("");
  const [walletGroupFilter, setWalletGroupFilter] = useState<GroupFilter>("all");
  const [walletFilter, setWalletFilter] = useState("");
  const [chainFilter, setChainFilter] = useState("");
  const [query, setQuery] = useState("");
  const [loading, setLoading] = useState(true);
  const [queueing, setQueueing] = useState(false);
  const [confirmQueue, setConfirmQueue] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [broken, setBroken] = useState<Set<number>>(new Set());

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
    if (walletFilter && !formWalletIds.has(Number(walletFilter))) {
      setWalletFilter("");
    }
  }, [walletFilter, formWalletIds]);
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
      setTasks(await ipc<MintTaskRow[]>("transfer_list"));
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
      void ipc<MintTaskRow[]>("transfer_list")
        .then((rows) => {
          if (alive) setTasks(rows);
        })
        .catch(() => {});
    }, 4000);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, []);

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
  const toValid = isAddress(to.trim());

  function toggle(id: number) {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  function selectAllVisible() {
    setSelected((prev) => {
      const next = new Set(prev);
      for (const n of filtered) next.add(n.id);
      return next;
    });
  }

  async function queue() {
    if (selected.size === 0) {
      setErr("Select at least one NFT.");
      return;
    }
    if (!toValid) {
      setErr("Destination must be a 0x address.");
      return;
    }
    setConfirmQueue(false);
    setQueueing(true);
    setErr(null);
    try {
      const payloadAmounts: Record<number, number> = {};
      for (const id of selected) {
        if (amounts[id] && amounts[id] > 1) {
          payloadAmounts[id] = amounts[id];
        }
      }
      const rows = await ipc<MintTaskRow[]>("transfer_enqueue", {
        itemIds: [...selected],
        to: to.trim(),
        amounts: Object.keys(payloadAmounts).length > 0 ? payloadAmounts : null,
      });
      setTasks(await ipc<MintTaskRow[]>("transfer_list"));
      setSelected(new Set());
      setAmounts({});
      pushToast(`Queued ${rows.length} NFT transfer(s).`, "ok");
    } catch (e) {
      setErr(String(e));
    } finally {
      setQueueing(false);
    }
  }

  async function cancel(id: number) {
    try {
      await ipc("transfer_cancel", { id });
      setTasks(await ipc<MintTaskRow[]>("transfer_list"));
    } catch (e) {
      setErr(String(e));
    }
  }

  async function retry(id: number) {
    try {
      await ipc("transfer_retry", { id });
      setTasks(await ipc<MintTaskRow[]>("transfer_list"));
    } catch (e) {
      setErr(String(e));
    }
  }

  return (
    <div className="p-6">
      <PageHeader
        suite="Portfolio"
        title="Transfer"
        subtitle="Send cached NFTs with the durable mint-task engine"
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
          <label className="min-w-72 flex-1">
            <span className="mb-1 block font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
              Destination address
            </span>
            <input
              value={to}
              onChange={(e) => setTo(e.target.value)}
              placeholder="0x..."
              spellCheck={false}
              className={cn(
                "w-full rounded-lg border bg-bg px-3 py-2 font-mono text-[13px] outline-none focus:border-accent",
                to && !toValid ? "border-danger/60" : "border-line",
              )}
            />
          </label>
          <div className="flex items-center gap-2 pb-0.5">
            <span className="text-[12px] text-muted">
              {selected.size} selected
            </span>
            <button
              onClick={() => setConfirmQueue(true)}
              disabled={queueing || selected.size === 0 || !toValid}
              className="inline-flex items-center gap-1.5 rounded-lg bg-accent px-3 py-2 text-[13px] font-medium text-white hover:opacity-90 disabled:opacity-50"
            >
              {queueing ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Send className="h-3.5 w-3.5" />
              )}
              Queue transfers
            </button>
            {selected.size > 0 ? (
              <button
                onClick={() => {
                  setSelected(new Set());
                  setAmounts({});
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

      {loading ? (
        <div className="rounded-[14px] border border-line bg-card p-6 text-[13px] text-muted">
          Loading cached NFTs...
        </div>
      ) : filtered.length === 0 ? (
        <div className="rounded-[14px] border border-line bg-card">
          <EmptyState
            title="No cached NFTs"
            description="Run an NFT Checker scan from a wallet first, then come back to transfer."
          />
        </div>
      ) : (
        <div className="grid grid-cols-2 gap-3 md:grid-cols-3 xl:grid-cols-4 2xl:grid-cols-5">
          {filtered.map((n) => {
            const on = selected.has(n.id);
            const w = n.wallet_id != null ? walletMap.get(n.wallet_id) : null;
            return (
              <div
                key={n.id}
                role="button"
                tabIndex={0}
                onClick={() => toggle(n.id)}
                onKeyDown={(e) => {
                  if (e.target !== e.currentTarget) return;
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    toggle(n.id);
                  }
                }}
                className={cn(
                  "group relative cursor-pointer overflow-hidden rounded-[14px] border bg-card text-left transition",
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
                  {n.standard === "erc1155" ? (
                    <span className="absolute right-2 top-2 rounded-md bg-accent/90 px-1.5 py-0.5 font-mono text-[10px] font-semibold text-white">
                      ERC-1155 ×{n.quantity ?? 1}
                    </span>
                  ) : null}
                </div>
                <div className="p-2.5">
                  <div className="truncate text-[13px] text-fg">{nftLabel(n)}</div>
                  <div className="mt-0.5 flex items-center justify-between gap-2 font-mono text-[10.5px] text-muted">
                    <span className="truncate">
                      {chainMap.get(n.chain_id)?.name ?? `chain ${n.chain_id}`}
                    </span>
                    <span className="shrink-0">#{n.token_id}</span>
                  </div>
                  <div className="mt-1 flex items-center justify-between gap-1 text-[10.5px] text-muted">
                    <span className="truncate">
                      {w ? w.label : `wallet #${n.wallet_id}`}
                    </span>
                    {on && n.standard === "erc1155" && (n.quantity ?? 1) > 1 ? (
                      <input
                        type="number"
                        min={1}
                        max={n.quantity ?? 1}
                        value={amounts[n.id] ?? 1}
                        onClick={(e) => e.stopPropagation()}
                        onChange={(e) => {
                          const v = Math.max(
                            1,
                            Math.min(n.quantity ?? 1, Number(e.target.value) || 1),
                          );
                          setAmounts((prev) => ({ ...prev, [n.id]: v }));
                        }}
                        className="w-14 rounded border border-line bg-bg px-1 py-0.5 text-right font-mono text-[10px] text-fg"
                        title="ERC-1155 quantity to send"
                      />
                    ) : null}
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      )}

      <div className="mt-6">
        <div className="mb-2 flex items-center justify-between">
          <h2 className="text-[13px] font-medium text-fg">Transfer queue</h2>
          <span className="font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
            {tasks.length} task(s) · live poll 4s
          </span>
        </div>
        {tasks.length === 0 ? (
          <div className="rounded-[14px] border border-line bg-card p-4 text-[12px] text-muted">
            No transfers queued yet.
          </div>
        ) : (
          <div className="divide-y divide-line overflow-hidden rounded-[14px] border border-line bg-card">
            {tasks.map((t) => {
              const st = statusTone(t.status);
              const { to: dest, tokenId, amount, standard } = transferParts(
                t.calldata,
              );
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
                      {shortAddress(t.contract, 6)}
                      {tokenId ? (
                        <span className="text-muted"> · #{tokenId}</span>
                      ) : null}
                      {standard === "ERC-1155" ? (
                        <span className="ml-1.5 rounded bg-accent/20 px-1 py-0.5 text-[10px] text-accent">
                          ERC-1155 ×{amount ?? t.quantity}
                        </span>
                      ) : null}
                    </div>
                    <div className="truncate text-[10.5px] text-muted">
                      {w ? w.label : t.wallet_id != null ? `#${t.wallet_id}` : "—"}
                      {chain ? ` · ${chain.name}` : ""}
                      {dest ? ` → ${shortAddress(dest, 4)}` : ""}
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
                        onClick={() => void cancel(t.id)}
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
                        onClick={() => void retry(t.id)}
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
        open={confirmQueue}
        title="Queue NFT transfers"
        body={
          <>
            Send {selected.size} NFT(s) to{" "}
            <span className="font-mono text-fg">{to.trim()}</span>? Each NFT is
            a separate on-chain transaction.
          </>
        }
        confirmLabel="Queue transfers"
        busy={queueing}
        onConfirm={() => void queue()}
        onClose={() => setConfirmQueue(false)}
      />
    </div>
  );
}
