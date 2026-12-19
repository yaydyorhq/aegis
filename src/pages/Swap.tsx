import { requestQuote, reserveWei, validFixedAmount } from "../lib/swapQuote";
import { formatUnits } from "../lib/units";
import { useCallback, useEffect, useLayoutEffect, useRef, useMemo, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  ArrowDownUp,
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
import type {
  ChainRow,
  MintTaskRow,
  SwapAsset,
  SwapBatchResult,
  SwapQuoteResult,
  SwapWalletRunResult,
  WalletTokenBalance,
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

export function SwapPage() {
  const { wallets, groups, load: loadWallets } = useWalletStore();
  const [chains, setChains] = useState<ChainRow[]>([]);
  const [chainId, setChainId] = useState<number>(1);
  const [destinationChainId, setDestinationChainId] = useState<number>(1);
  const [assets, setAssets] = useState<SwapAsset[]>([]);
  const [destAssets, setDestAssets] = useState<SwapAsset[]>([]);
  const [tokenInAddr, setTokenInAddr] = useState<string>(
    "0x0000000000000000000000000000000000000000",
  );
  const [tokenOutAddr, setTokenOutAddr] = useState<string>("");
  const [customTokenInput, setCustomTokenInput] = useState("");
  const [resolvingCustom, setResolvingCustom] = useState(false);

  const [walletGroupFilter, setWalletGroupFilter] = useState<GroupFilter>("all");
  const [selectedWallets, setSelectedWallets] = useState<Set<number>>(
    new Set(),
  );
  const [balances, setBalances] = useState<Map<number, WalletTokenBalance>>(
    new Map(),
  );
  const [loadingBalances, setLoadingBalances] = useState(false);

  const [amountMode, setAmountMode] = useState<"fixed" | "max">("fixed");
  const [amount, setAmount] = useState("");
  const [gasReserveEth, setGasReserveEth] = useState("0.0003");
  const [slippageBps, setSlippageBps] = useState<number>(50);

  const [quote, setQuote] = useState<SwapQuoteResult | null>(null);
  const [quoting, setQuoting] = useState(false);
  const [executing, setExecuting] = useState(false);
  const [confirmExecute, setConfirmExecute] = useState(false);
  const [runResults, setRunResults] = useState<SwapWalletRunResult[]>([]);
  const [tasks, setTasks] = useState<MintTaskRow[]>([]);
  const [err, setErr] = useState<string | null>(null);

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
  const enabledChains = useMemo(
    () => chains.filter((c) => c.enabled),
    [chains],
  );

  const tokenIn = useMemo(
    () =>
      assets.find(
        (a) => a.chain_id === chainId && a.address.toLowerCase() === tokenInAddr.toLowerCase(),
      ) ?? null,
    [assets, tokenInAddr, chainId],
  );
  const tokenOut = useMemo(
    () =>
      destAssets.find(
        (a) => a.chain_id === destinationChainId && a.address.toLowerCase() === tokenOutAddr.toLowerCase(),
      ) ?? null,
    [destAssets, tokenOutAddr, destinationChainId],
  );

  const loadInitial = useCallback(async () => {
    try {
      const [c, t] = await Promise.all([
        ipc<ChainRow[]>("chain_list"),
        ipc<MintTaskRow[]>("swap_list"),
      ]);
      setChains(c);
      setTasks(t);
      await loadWallets();
      const en = c.filter((x) => x.enabled);
      if (en.length > 0) {
        setChainId((prev) =>
          en.some((x) => x.chain_id === prev) ? prev : en[0].chain_id,
        );
        setDestinationChainId((prev) =>
          en.some((x) => x.chain_id === prev) ? prev : en[0].chain_id,
        );
      }
    } catch (e) {
      setErr(String(e));
    }
  }, [loadWallets]);

  useEffect(() => {
    void loadInitial();
  }, [loadInitial]);

  useEffect(() => {
    let alive = true;
    void ipc<SwapAsset[]>("swap_assets", { chainId })
      .then((list) => {
        if (!alive) return;
        setAssets(list);
        const nat = list.find((a) => a.is_native) ?? list[0];
        if (nat) setTokenInAddr(nat.address);
        setQuote(null);
      })
      .catch((e) => {
        if (alive) setErr(String(e));
      });
    return () => {
      alive = false;
    };
  }, [chainId]);

  useEffect(() => {
    let alive = true;
    void ipc<SwapAsset[]>("swap_assets", { chainId: destinationChainId })
      .then((list) => {
        if (!alive) return;
        setDestAssets(list);
        const preferred =
          list.find((a) => a.symbol === "USDG") ??
          list.find((a) => a.is_wrapped_native) ??
          list[1] ??
          list[0];
        setTokenOutAddr((prev) =>
          list.some(
            (a) => a.address.toLowerCase() === prev.toLowerCase(),
          )
            ? prev
            : (preferred?.address ?? ""),
        );
        setQuote(null);
      })
      .catch((e) => {
        if (alive) setErr(String(e));
      });
    return () => {
      alive = false;
    };
  }, [destinationChainId]);

  const balanceRevision = useRef(0);
  const quoteRevision = useRef(0);
  useLayoutEffect(() => {
    balanceRevision.current++;
    setBalances(new Map());
    setLoadingBalances(false);
  }, [chainId, tokenIn, wallets]);

  useLayoutEffect(() => {
    quoteRevision.current++;
    setQuoting(false);
    setQuote(null);
    setConfirmExecute(false);
  }, [chainId, destinationChainId, tokenIn, tokenOut, selectedWallets,
    amountMode, amount, gasReserveEth, slippageBps, walletGroupFilter]);

  const refreshBalances = useCallback(async () => {
    if (!tokenIn || wallets.length === 0) return;
    const revision = ++balanceRevision.current;
    setLoadingBalances(true);
    try {
      const rows = await ipc<WalletTokenBalance[]>("swap_balances", {
        chainId,
        tokenAddress: tokenIn.address,
        decimals: tokenIn.decimals,
        walletIds: wallets.map((w) => w.id),
      });
      const m = new Map<number, WalletTokenBalance>();
      for (const r of rows) m.set(r.wallet_id, r);
      if (revision === balanceRevision.current) setBalances(m);
    } catch {
      // ignore transient RPC errors on balance poll
    } finally {
      if (revision === balanceRevision.current) setLoadingBalances(false);
    }
  }, [chainId, tokenIn, wallets]);

  useEffect(() => {
    void refreshBalances();
  }, [refreshBalances]);

  useEffect(() => {
    let alive = true;
    const t = setInterval(() => {
      void ipc<MintTaskRow[]>("swap_list")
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

  function flipPair() {
    if (destinationChainId !== chainId) {
      setErr("Flip is only available for same-chain swaps.");
      return;
    }
    setErr(null);
    setTokenInAddr(tokenOutAddr);
    setTokenOutAddr(tokenInAddr);
    setQuote(null);
  }

  function setWrapPair(unwrap: boolean) {
    const nat = assets.find((a) => a.is_native);
    const wrap = assets.find((a) => a.is_wrapped_native);
    if (!nat || !wrap) return;
    setErr(null);
    setDestinationChainId(chainId);
    setDestAssets(assets);
    if (unwrap) {
      setTokenInAddr(wrap.address);
      setTokenOutAddr(nat.address);
    } else {
      setTokenInAddr(nat.address);
      setTokenOutAddr(wrap.address);
    }
    setQuote(null);
  }

  async function addCustomToken() {
    const addr = customTokenInput.trim();
    if (!isAddress(addr)) {
      setErr("Custom token must be a valid 0x address.");
      return;
    }
    setResolvingCustom(true);
    setErr(null);
    try {
      const asset = await ipc<SwapAsset>("swap_resolve_token", {
        chainId: destinationChainId,
        address: addr,
      });
      setDestAssets((prev) => {
        if (prev.some((a) => a.address.toLowerCase() === asset.address.toLowerCase()))
          return prev;
        return [...prev, asset];
      });
      if (destinationChainId === chainId) {
        setAssets((prev) => {
          if (prev.some((a) => a.address.toLowerCase() === asset.address.toLowerCase()))
            return prev;
          return [...prev, asset];
        });
      }
      setTokenOutAddr(asset.address);
      setCustomTokenInput("");
      pushToast(`Resolved ${asset.symbol} (${asset.decimals} decimals).`, "ok");
    } catch (e) {
      setErr(String(e));
    } finally {
      setResolvingCustom(false);
    }
  }

  function toggleWallet(id: number) {
    setSelectedWallets((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  function selectAllFormWallets() {
    setSelectedWallets(new Set(formWallets.map((w) => w.id)));
  }

  const nativeMax = amountMode === "max" && !!tokenIn?.is_native;
  const reserve = reserveWei(nativeMax, gasReserveEth);
  const inputError = reserve === null
    ? "Check the native gas reserve."
    : amountMode === "fixed" && tokenIn && !validFixedAmount(amount, tokenIn.decimals)
      ? `Enter a positive amount with at most ${tokenIn.decimals} decimal places.`
      : null;

  async function previewQuote() {
    if (!tokenIn || !tokenOut || inputError || reserve === null) {
      setErr(inputError ?? "Choose both tokens.");
      return;
    }
    let quoteWid = [...selectedWallets][0] ?? formWallets[0]?.id;
    if (!quoteWid) {
      setErr("Create or unlock a wallet first.");
      return;
    }
    let quoteAmt = amount.trim();
    if (amountMode === "max") {
      const ids =
        selectedWallets.size > 0 ? [...selectedWallets] : [quoteWid];
      quoteAmt = "";
      for (const id of ids) {
        const b = balances.get(id);
        if (!b) continue;
        const spendable = BigInt(b.balance_wei) - reserve;
        if (spendable > 0n) {
          quoteWid = id;
          quoteAmt = formatUnits(spendable.toString(), tokenIn.decimals);
          break;
        }
      }
      if (!quoteAmt) {
        setErr("No spendable balance found. Refresh balances and check the reserve.");
        return;
      }
    }
    await requestQuote(
      quoteRevision,
      () => ipc<SwapQuoteResult>("swap_quote", {
        walletId: quoteWid,
        originChainId: chainId,
        destinationChainId,
        tokenInAddress: tokenInAddr,
        tokenOutAddress: tokenOutAddr,
        amount: quoteAmt,
        slippageBps,
      }),
      setQuote,
      setErr,
      setQuoting,
    );
  }

  async function executeBatch() {
    if (!tokenIn || !tokenOut || inputError) {
      setConfirmExecute(false);
      setErr(inputError ?? "Choose both tokens.");
      return;
    }
    if (selectedWallets.size === 0) {
      setErr("Select at least one wallet.");
      return;
    }
    setConfirmExecute(false);
    setExecuting(true);
    setErr(null);
    setRunResults([]);
    try {
      const res = await ipc<SwapBatchResult>("swap_enqueue", {
        walletIds: [...selectedWallets],
        originChainId: chainId,
        destinationChainId,
        tokenInAddress: tokenInAddr,
        tokenOutAddress: tokenOutAddr,
        amountMode,
        amount: amount.trim() || "0",
        slippageBps,
        gasReserveEth: nativeMax ? gasReserveEth.trim() || "0.0003" : null,
        rpcEndpoints: null,
      });
      setRunResults(res.results);
      // A status refresh failure must not imply the enqueue failed.
      void ipc<MintTaskRow[]>("swap_list").then(setTasks).catch(() => {});
      void refreshBalances();
      if (res.failed_wallets === 0) {
        pushToast(`Queued swaps for ${res.queued_wallets} wallet(s).`, "ok");
      } else {
        pushToast(
          `Queued ${res.queued_wallets} wallet(s), ${res.failed_wallets} failed.`,
          "warn",
        );
      }
    } catch (e) {
      setErr(String(e));
    } finally {
      setExecuting(false);
    }
  }

  async function cancelTask(id: number) {
    try {
      await ipc("mint_cancel", { id });
      setTasks(await ipc<MintTaskRow[]>("swap_list"));
    } catch (e) {
      setErr(String(e));
    }
  }

  async function retryTask(id: number) {
    try {
      await ipc("mint_retry", { id });
      setTasks(await ipc<MintTaskRow[]>("swap_list"));
    } catch (e) {
      setErr(String(e));
    }
  }

  const nativeAsset = useMemo(
    () => assets.find((a) => a.is_native) ?? null,
    [assets],
  );
  const wrappedAsset = useMemo(
    () => assets.find((a) => a.is_wrapped_native) ?? null,
    [assets],
  );
  const canWrap = nativeAsset != null && wrappedAsset != null;

  return (
    <div className="p-6">
      <PageHeader
        suite="Operations"
        title="Swap"
        subtitle="Multi-wallet same-chain & cross-chain swaps and WETH wrap/unwrap via Relay API + durable task engine"
        action={
          <div className="flex items-center gap-2">
            <button
              onClick={() => setWrapPair(false)}
              disabled={!canWrap}
              className="rounded-lg border border-line bg-card px-2.5 py-1.5 text-[12px] text-muted hover:text-fg disabled:opacity-40"
            >
              {nativeAsset?.symbol ?? "ETH"} → {wrappedAsset?.symbol ?? "WETH"}
            </button>
            <button
              onClick={() => setWrapPair(true)}
              disabled={!canWrap}
              className="rounded-lg border border-line bg-card px-2.5 py-1.5 text-[12px] text-muted hover:text-fg disabled:opacity-40"
            >
              {wrappedAsset?.symbol ?? "WETH"} → {nativeAsset?.symbol ?? "ETH"}
            </button>
            <button
              onClick={() => void refreshBalances()}
              className="inline-flex items-center gap-1.5 rounded-lg border border-line bg-card px-3 py-2 text-[13px] text-fg hover:border-muted/40"
            >
              <RefreshCw
                className={cn("h-3.5 w-3.5", loadingBalances && "animate-spin")}
              />
              Refresh
            </button>
          </div>
        }
      />

      {err ? <div className="mb-3 text-[12px] text-danger">{err}</div> : null}

      <div className="grid grid-cols-1 gap-4 lg:grid-cols-12">
        {/* Left: Swap Spec Card */}
        <div className="space-y-4 rounded-[14px] border border-line bg-card p-4 lg:col-span-5">
          <div className="grid grid-cols-2 gap-2">
            <label className="block">
              <span className="mb-1 block font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
                Origin chain
              </span>
              <select
                value={chainId}
                onChange={(e) => {
                  const next = Number(e.target.value);
                  setDestinationChainId((prev) =>
                    prev === chainId ? next : prev,
                  );
                  setChainId(next);
                  setQuote(null);
                }}
                className="w-full rounded-lg border border-line bg-bg px-3 py-2 text-[13px] outline-none focus:border-accent"
              >
                {enabledChains.map((c) => (
                  <option key={c.id} value={c.chain_id}>
                    {c.name} ({c.symbol})
                  </option>
                ))}
              </select>
            </label>
            <label className="block">
              <span className="mb-1 block font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
                Destination chain
              </span>
              <select
                value={destinationChainId}
                onChange={(e) => {
                  setDestinationChainId(Number(e.target.value));
                  setQuote(null);
                }}
                className="w-full rounded-lg border border-line bg-bg px-3 py-2 text-[13px] outline-none focus:border-accent"
              >
                {enabledChains.map((c) => (
                  <option key={c.id} value={c.chain_id}>
                    {c.name} ({c.symbol})
                  </option>
                ))}
              </select>
            </label>
          </div>

          <div className="space-y-2">
            <label className="block">
              <span className="mb-1 block font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
                From Token (Input)
              </span>
              <select
                value={tokenInAddr}
                onChange={(e) => {
                  setTokenInAddr(e.target.value);
                  setQuote(null);
                }}
                className="w-full rounded-lg border border-line bg-bg px-3 py-2 text-[13px] outline-none focus:border-accent"
              >
                {assets.map((a) => (
                  <option key={a.address} value={a.address}>
                    {a.symbol} — {a.name}
                  </option>
                ))}
              </select>
            </label>

            <div className="flex justify-center">
              <button
                type="button"
                onClick={flipPair}
                className="rounded-full border border-line bg-bg p-1.5 text-muted transition hover:border-accent hover:text-fg"
                title="Flip pair"
              >
                <ArrowDownUp className="h-4 w-4" />
              </button>
            </div>

            <label className="block">
              <span className="mb-1 block font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
                To Token (Output on destination)
              </span>
              <select
                value={tokenOutAddr}
                onChange={(e) => {
                  setTokenOutAddr(e.target.value);
                  setQuote(null);
                }}
                className="w-full rounded-lg border border-line bg-bg px-3 py-2 text-[13px] outline-none focus:border-accent"
              >
                {destAssets.map((a) => (
                  <option key={a.address} value={a.address}>
                    {a.symbol} — {a.name}
                  </option>
                ))}
              </select>
            </label>
          </div>

          <div className="flex gap-2">
            <input
              value={customTokenInput}
              onChange={(e) => setCustomTokenInput(e.target.value)}
              placeholder="Add custom destination ERC-20 (0x...)"
              spellCheck={false}
              className="flex-1 rounded-lg border border-line bg-bg px-2.5 py-1.5 font-mono text-[12px] outline-none focus:border-accent"
            />
            <button
              type="button"
              onClick={() => void addCustomToken()}
              disabled={resolvingCustom || !customTokenInput.trim()}
              className="rounded-lg border border-line bg-bg px-2.5 py-1.5 text-[12px] text-fg hover:border-muted/40 disabled:opacity-50"
            >
              {resolvingCustom ? "Resolving…" : "Add Token"}
            </button>
          </div>

          <div className="grid grid-cols-2 gap-2">
            <div>
              <span className="mb-1 block font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
                Amount Mode
              </span>
              <div className="flex rounded-lg border border-line bg-bg p-0.5">
                <button
                  type="button"
                  onClick={() => setAmountMode("fixed")}
                  className={cn(
                    "flex-1 rounded-md py-1.5 text-[12px] font-medium",
                    amountMode === "fixed"
                      ? "bg-card text-fg shadow-sm"
                      : "text-muted hover:text-fg",
                  )}
                >
                  Fixed
                </button>
                <button
                  type="button"
                  onClick={() => setAmountMode("max")}
                  className={cn(
                    "flex-1 rounded-md py-1.5 text-[12px] font-medium",
                    amountMode === "max"
                      ? "bg-card text-fg shadow-sm"
                      : "text-muted hover:text-fg",
                  )}
                >
                  Max Balance
                </button>
              </div>
            </div>

            <div>
              <span className="mb-1 block font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
                Slippage
              </span>
              <select
                value={slippageBps}
                onChange={(e) => {
                  setSlippageBps(Number(e.target.value));
                  setQuote(null);
                }}
                className="w-full rounded-lg border border-line bg-bg px-3 py-2 text-[12.5px] outline-none focus:border-accent"
              >
                <option value={50}>0.5%</option>
                <option value={100}>1.0%</option>
                <option value={300}>3.0%</option>
                <option value={500}>5.0%</option>
              </select>
            </div>
          </div>

          {amountMode === "fixed" ? (
            <label className="block">
              <span className="mb-1 block font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
                Amount per wallet ({tokenIn?.symbol ?? ""})
              </span>
              <input
                value={amount}
                onChange={(e) => {
                  setAmount(e.target.value);
                  setQuote(null);
                }}
                placeholder="0.01"
                spellCheck={false}
                className="w-full rounded-lg border border-line bg-bg px-3 py-2 font-mono text-[13px] outline-none focus:border-accent"
              />
            </label>
          ) : (
            <label className="block">
              <span className="mb-1 block font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
                Native gas reserve to keep (ETH)
              </span>
              <input
                disabled={!nativeMax}
                value={gasReserveEth}
                onChange={(e) => setGasReserveEth(e.target.value)}
                placeholder="0.0003"
                spellCheck={false}
                className="w-full rounded-lg border border-line bg-bg px-3 py-2 font-mono text-[13px] outline-none focus:border-accent"
              />
            </label>
          )}

          <div className="flex gap-2 pt-1">
            <button
              type="button"
              onClick={() => void previewQuote()}
              disabled={quoting || !tokenIn || !tokenOut}
              className="flex-1 inline-flex items-center justify-center gap-1.5 rounded-lg border border-line bg-bg px-3 py-2 text-[13px] font-medium text-fg hover:border-muted/40 disabled:opacity-50"
            >
              {quoting ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : null}
              Preview Quote
            </button>
            <button
              type="button"
              onClick={() => inputError ? setErr(inputError) : setConfirmExecute(true)}
              disabled={executing || !tokenIn || !tokenOut || selectedWallets.size === 0}
              className="flex-1 inline-flex items-center justify-center gap-1.5 rounded-lg bg-accent px-3 py-2 text-[13px] font-medium text-white hover:opacity-90 disabled:opacity-50"
            >
              {executing ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Send className="h-3.5 w-3.5" />
              )}
              Swap ({selectedWallets.size})
            </button>
          </div>

          {quote ? (
            <div className="space-y-1.5 rounded-lg border border-line bg-bg p-3 font-mono text-[11.5px]">
              <div className="flex justify-between">
                <span className="text-muted">Operation</span>
                <span className="uppercase text-accent">{quote.operation}</span>
              </div>
              <div className="flex justify-between">
                <span className="text-muted">Route</span>
                <span>
                  {chainMap.get(quote.origin_chain_id)?.name ??
                    quote.origin_chain_id}
                  {" → "}
                  {chainMap.get(quote.destination_chain_id)?.name ??
                    quote.destination_chain_id}
                </span>
              </div>
              <div className="flex justify-between">
                <span className="text-muted">Input</span>
                <span className="text-fg">
                  {quote.amount_in_display} {quote.token_in.symbol}
                </span>
              </div>
              <div className="flex justify-between">
                <span className="text-muted">Expected Output</span>
                <span className="font-semibold text-ok">
                  {quote.amount_out_display} {quote.token_out.symbol}
                </span>
              </div>
              <div className="flex justify-between">
                <span className="text-muted">Minimum Output</span>
                <span className="text-muted">
                  {quote.min_amount_out_display} {quote.token_out.symbol}
                </span>
              </div>
              {quote.rate ? (
                <div className="flex justify-between">
                  <span className="text-muted">Rate</span>
                  <span>
                    1 {quote.token_in.symbol} ≈ {quote.rate}{" "}
                    {quote.token_out.symbol}
                  </span>
                </div>
              ) : null}
              <div className="flex justify-between">
                <span className="text-muted">Transactions</span>
                <span>
                  {quote.steps.map((s) => s.step_id).join(" → ")}
                </span>
              </div>
            </div>
          ) : null}
        </div>

        {/* Right: Multi-Wallet Selector & Balances */}
        <div className="rounded-[14px] border border-line bg-card p-4 lg:col-span-7">
          <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <select
                value={walletGroupFilter}
                onChange={(e) => {
                  const v = e.target.value;
                  setSelectedWallets(new Set());
                  setWalletGroupFilter(
                    v === "all" || v === "ungrouped" ? v : Number(v),
                  );
                }}
                className="rounded-lg border border-line bg-bg px-2.5 py-1.5 text-[12.5px] outline-none focus:border-accent"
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
              <button
                type="button"
                onClick={selectAllFormWallets}
                className="rounded-lg border border-line bg-bg px-2.5 py-1.5 text-[12px] text-fg hover:border-muted/40"
              >
                Select all ({formWallets.length})
              </button>
              {selectedWallets.size > 0 ? (
                <button
                  type="button"
                  onClick={() => setSelectedWallets(new Set())}
                  className="rounded-lg border border-line px-2.5 py-1.5 text-[12px] text-muted hover:text-fg"
                >
                  Clear
                </button>
              ) : null}
            </div>
            <span className="font-mono text-[11px] text-muted">
              {selectedWallets.size} selected
            </span>
          </div>

          {formWallets.length === 0 ? (
            <EmptyState
              title="No wallets"
              description="Add or unlock wallets in Wallets page first."
            />
          ) : (
            <div className="max-h-96 divide-y divide-line overflow-y-auto rounded-lg border border-line bg-bg">
              {formWallets.map((w) => {
                const on = selectedWallets.has(w.id);
                const bal = balances.get(w.id);
                const g =
                  w.group_id != null ? groupNames.get(w.group_id) : null;
                return (
                  <button
                    key={w.id}
                    type="button"
                    onClick={() => toggleWallet(w.id)}
                    className={cn(
                      "flex w-full items-center justify-between gap-3 px-3 py-2 text-left text-[12.5px] transition",
                      on ? "bg-accent/10" : "hover:bg-card",
                    )}
                  >
                    <div className="flex items-center gap-2.5">
                      {on ? (
                        <CheckSquare className="h-4 w-4 text-accent" />
                      ) : (
                        <Square className="h-4 w-4 text-muted" />
                      )}
                      <div>
                        <div className="font-medium text-fg">
                          {w.label}
                          {g ? (
                            <span className="ml-1.5 rounded bg-line px-1.5 py-0.5 text-[10px] text-muted">
                              {g}
                            </span>
                          ) : null}
                        </div>
                        <div className="font-mono text-[11px] text-muted">
                          {shortAddress(w.address, 6)}
                        </div>
                      </div>
                    </div>
                    <div className="text-right font-mono text-[11.5px]">
                      <div className="text-fg">
                        {bal ? bal.balance_display : "—"}{" "}
                        <span className="text-muted">
                          {tokenIn?.symbol ?? ""}
                        </span>
                      </div>
                      {!tokenIn?.is_native && bal ? (
                        <div className="text-[10px] text-muted">
                          {bal.native_display} native
                        </div>
                      ) : null}
                    </div>
                  </button>
                );
              })}
            </div>
          )}

          {runResults.length > 0 ? (
            <div className="mt-3 space-y-1 border-t border-line pt-3 font-mono text-[11.5px]">
              {runResults.map((r) => (
                <div
                  key={r.wallet_id}
                  className="flex items-center justify-between"
                >
                  <span>
                    {r.label} ({shortAddress(r.address)}): {r.amount_in_display}{" "}
                    → {r.amount_out_display}
                  </span>
                  <span className={r.ok ? "text-ok" : "text-danger"}>
                    {r.ok
                      ? `queued (${r.task_ids.map((id) => `#${id}`).join(", ")})`
                      : r.error}
                  </span>
                </div>
              ))}
            </div>
          ) : null}
        </div>
      </div>

      {/* Swap Task Queue */}
      <div className="mt-6">
        <div className="mb-2 flex items-center justify-between">
          <h2 className="text-[13px] font-medium text-fg">Swap queue</h2>
          <span className="font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
            {tasks.length} task(s) · live poll 4s
          </span>
        </div>
        {tasks.length === 0 ? (
          <div className="rounded-[14px] border border-line bg-card p-4 text-[12px] text-muted">
            No swap transactions queued yet.
          </div>
        ) : (
          <div className="divide-y divide-line overflow-hidden rounded-[14px] border border-line bg-card">
            {tasks.map((t) => {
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
                      {t.function_name || "swap"} → {shortAddress(t.contract, 6)}
                    </div>
                    <div className="truncate text-[10.5px] text-muted">
                      {w ? w.label : t.wallet_id != null ? `#${t.wallet_id}` : "—"}
                      {chain ? ` · ${chain.name}` : ""}
                      {t.parameters ? ` · req ${shortAddress(t.parameters, 4)}` : ""}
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
        open={confirmExecute}
        title="Execute Multi-Wallet Swap"
        body={
          <>
            Queue{" "}
            <span className="font-mono text-fg">
              {tokenIn?.symbol ?? "Token"} → {tokenOut?.symbol ?? "Token"}
            </span>{" "}
            ({amountMode === "max" ? "MAX spendable" : `${amount} ${tokenIn?.symbol ?? ""}`})
            from {chainMap.get(chainId)?.name ?? chainId} to{" "}
            {chainMap.get(destinationChainId)?.name ?? destinationChainId}{" "}
            across {selectedWallets.size} wallet(s)?
          </>
        }
        confirmLabel="Queue Swaps"
        busy={executing}
        onConfirm={() => void executeBatch()}
        onClose={() => setConfirmExecute(false)}
      />
    </div>
  );
}
