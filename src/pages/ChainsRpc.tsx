import { Fragment, useCallback, useEffect, useState, type FormEvent } from "react";
import {
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  ExternalLink,
  Network,
  PlugZap,
  Plus,
  RefreshCw,
  Trash2,
  XCircle,
} from "lucide-react";
import { ipc } from "../lib/ipc";
import type { ChainRow, RpcTestResult } from "../lib/types";
import { EmptyState, PageHeader, StatusDot, Switch, pushToast } from "../components/ui";
import { cn } from "../lib/utils";

interface TestState {
  [id: number]: RpcTestResult;
}

interface RpcEndpointRow {
  id: number;
  chain_id: number;
  url: string;
  label: string;
  sort: number;
  enabled: boolean;
  last_ok: boolean | null;
  last_latency_ms: number | null;
  last_probe_at: number | null;
}

interface RpcHealthProbeResult {
  url: string;
  chain_id: number | null;
  block_number: number | null;
  eth_call_ok: boolean;
  latency_ms: number;
  error: string | null;
}

const CHAIN_PRESETS: {
  name: string;
  chainId: number;
  rpcUrl: string;
  symbol: string;
  explorer: string;
}[] = [
  {
    name: "Ethereum",
    chainId: 1,
    rpcUrl: "https://ethereum-rpc.publicnode.com",
    symbol: "ETH",
    explorer: "https://etherscan.io",
  },
  {
    name: "Base",
    chainId: 8453,
    rpcUrl: "https://mainnet.base.org",
    symbol: "ETH",
    explorer: "https://basescan.org",
  },
  {
    name: "Robinhood Chain",
    chainId: 4663,
    rpcUrl: "https://rpc.mainnet.chain.robinhood.com",
    symbol: "ETH",
    explorer: "https://robinhoodchain.blockscout.com",
  },
  {
    name: "ApeChain",
    chainId: 33139,
    rpcUrl: "https://rpc.apechain.com/http",
    symbol: "APE",
    explorer: "https://apescan.io",
  },
  {
    name: "Arbitrum One",
    chainId: 42161,
    rpcUrl: "https://arbitrum-one-rpc.publicnode.com",
    symbol: "ETH",
    explorer: "https://arbiscan.io",
  },
  {
    name: "Optimism",
    chainId: 10,
    rpcUrl: "https://optimism-rpc.publicnode.com",
    symbol: "ETH",
    explorer: "https://optimistic.etherscan.io",
  },
  {
    name: "Polygon",
    chainId: 137,
    rpcUrl: "https://polygon-bor-rpc.publicnode.com",
    symbol: "POL",
    explorer: "https://polygonscan.com",
  },
  {
    name: "BNB Chain",
    chainId: 56,
    rpcUrl: "https://bsc.meowrpc.com",
    symbol: "BNB",
    explorer: "https://bscscan.com",
  },
  {
    name: "Ink",
    chainId: 57073,
    rpcUrl: "https://rpc-gel.inkonchain.com",
    symbol: "ETH",
    explorer: "https://explorer.inkonchain.com",
  },
  {
    name: "Sepolia",
    chainId: 11155111,
    rpcUrl: "https://sepolia.gateway.tenderly.co",
    symbol: "ETH",
    explorer: "https://sepolia.etherscan.io",
  },
];

const PROVIDER_TEMPLATES: Record<number, { label: string; url: string }[]> = {
  1: [
    { label: "Alchemy ({key})", url: "https://eth-mainnet.g.alchemy.com/v2/{key}" },
    { label: "Ankr ({key})", url: "https://rpc.ankr.com/eth/{key}" },
    { label: "PublicNode", url: "https://ethereum-rpc.publicnode.com" },
  ],
  8453: [
    { label: "Alchemy ({key})", url: "https://base-mainnet.g.alchemy.com/v2/{key}" },
    { label: "Ankr ({key})", url: "https://rpc.ankr.com/base/{key}" },
    { label: "Base PublicNode", url: "https://base-rpc.publicnode.com" },
  ],
  4663: [
    { label: "Alchemy ({key})", url: "https://robinhood-mainnet.g.alchemy.com/v2/{key}" },
    { label: "Ankr ({key})", url: "https://rpc.ankr.com/robinhood_mainnet/{key}" },
    { label: "Robinhood Official", url: "https://rpc.mainnet.chain.robinhood.com" },
  ],
  33139: [
    { label: "Alchemy ({key})", url: "https://apechain-mainnet.g.alchemy.com/v2/{key}" },
    { label: "ApeChain Official", url: "https://rpc.apechain.com/http" },
  ],
  56: [
    { label: "Alchemy ({key})", url: "https://bnb-mainnet.g.alchemy.com/v2/{key}" },
    { label: "Ankr ({key})", url: "https://rpc.ankr.com/bsc/{key}" },
  ],
  11155111: [
    { label: "Alchemy ({key})", url: "https://eth-sepolia.g.alchemy.com/v2/{key}" },
    { label: "Ankr ({key})", url: "https://rpc.ankr.com/eth_sepolia/{key}" },
  ],
};

export function ChainsRpcPage() {
  const [chains, setChains] = useState<ChainRow[]>([]);
  const [tests, setTests] = useState<TestState>({});
  const [testing, setTesting] = useState<number | null>(null);
  const [testingAll, setTestingAll] = useState(false);
  const [showForm, setShowForm] = useState(false);
  const [form, setForm] = useState({
    name: "",
    chainId: "",
    rpcUrl: "",
    symbol: "ETH",
    explorer: "",
    enabled: true,
  });
  const [formProbe, setFormProbe] = useState<RpcHealthProbeResult | null>(null);
  const [probingForm, setProbingForm] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [editId, setEditId] = useState<number | null>(null);
  /** Expanded chain_id (EVM chain ID, e.g. 1, 8453, 4663). */
  const [expandedChainId, setExpandedChainId] = useState<number | null>(null);
  const [endpoints, setEndpoints] = useState<Record<number, RpcEndpointRow[]>>({});
  const [newUrl, setNewUrl] = useState("");
  const [newLabel, setNewLabel] = useState("");
  const [probing, setProbing] = useState<number | null>(null);

  const load = useCallback(async () => {
    try {
      setChains(await ipc<ChainRow[]>("chain_list"));
      setErr(null);
    } catch (e) {
      setErr(String(e));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  async function onTest(id: number) {
    setTesting(id);
    try {
      const r = await ipc<RpcTestResult>("chain_test", { id });
      setTests((t) => ({ ...t, [id]: r }));
    } catch (e) {
      setTests((t) => ({
        ...t,
        [id]: {
          ok: false,
          chain_id_returned: null,
          block_number: null,
          latency_ms: null,
          error: String(e),
        },
      }));
    } finally {
      setTesting(null);
    }
  }

  async function onTestAll() {
    setTestingAll(true);
    try {
      for (const c of chains.filter((x) => x.enabled !== 0)) {
        await onTest(c.id);
      }
    } finally {
      setTestingAll(false);
    }
  }

  function startEdit(c: ChainRow) {
    setEditId(c.id);
    setForm({
      name: c.name,
      chainId: String(c.chain_id),
      rpcUrl: c.rpc_url,
      symbol: c.symbol,
      explorer: c.explorer ?? "",
      enabled: c.enabled !== 0,
    });
    setFormProbe(null);
    setShowForm(true);
    setErr(null);
  }

  function resetForm() {
    setEditId(null);
    setForm({
      name: "",
      chainId: "",
      rpcUrl: "",
      symbol: "ETH",
      explorer: "",
      enabled: true,
    });
    setFormProbe(null);
    setShowForm(false);
  }

  function openAdd() {
    setEditId(null);
    setForm({
      name: "",
      chainId: "",
      rpcUrl: "",
      symbol: "ETH",
      explorer: "",
      enabled: true,
    });
    setFormProbe(null);
    setShowForm(true);
    setErr(null);
  }

  async function onProbeFormUrl() {
    const rpc = form.rpcUrl.trim();
    if (!rpc) return;
    setProbingForm(true);
    setFormProbe(null);
    try {
      const res = await ipc<RpcHealthProbeResult>("chain_probe", { rpcUrl: rpc });
      setFormProbe(res);
      if (res.chain_id && !form.chainId) {
        setForm((f) => ({ ...f, chainId: String(res.chain_id) }));
      }
    } catch (e) {
      setErr(String(e));
    } finally {
      setProbingForm(false);
    }
  }

  async function onSave(e: FormEvent) {
    e.preventDefault();
    setErr(null);
    try {
      const chainIdNum = Number(form.chainId);
      if (!Number.isInteger(chainIdNum) || chainIdNum <= 0) {
        setErr("Chain ID must be a positive integer");
        return;
      }
      const rpc = form.rpcUrl.trim();
      if (!/^https?:\/\//.test(rpc)) {
        setErr("RPC must start with http:// or https://");
        return;
      }
      if (!form.name.trim()) {
        setErr("Name is required");
        return;
      }
      await ipc("chain_upsert", {
        chain: {
          id: editId,
          name: form.name.trim(),
          chain_id: chainIdNum,
          rpc_url: rpc,
          symbol: form.symbol.trim() || "ETH",
          explorer: form.explorer.trim() || null,
          enabled: form.enabled,
        },
      });
      pushToast(`Saved ${form.name.trim()}`, "ok");
      resetForm();
      await load();
    } catch (e) {
      setErr(String(e));
    }
  }

  async function onToggleChainEnabled(c: ChainRow) {
    setErr(null);
    try {
      await ipc("chain_upsert", {
        chain: {
          id: c.id,
          name: c.name,
          chain_id: c.chain_id,
          rpc_url: c.rpc_url,
          symbol: c.symbol,
          explorer: c.explorer,
          enabled: c.enabled === 0,
        },
      });
      await load();
    } catch (e) {
      setErr(String(e));
    }
  }

  async function onDelete(id: number) {
    try {
      await ipc("chain_delete", { id });
      await load();
    } catch (e) {
      setErr(String(e));
    }
  }

  async function loadEndpoints(evmChainId: number) {
    try {
      const rows = await ipc<RpcEndpointRow[]>("rpc_endpoint_list", {
        chainId: evmChainId,
      });
      setEndpoints((all) => ({ ...all, [evmChainId]: rows }));
    } catch (e) {
      setErr(String(e));
    }
  }

  async function toggleEndpoints(evmChainId: number) {
    if (expandedChainId === evmChainId) {
      setExpandedChainId(null);
      return;
    }
    setExpandedChainId(evmChainId);
    setNewUrl("");
    setNewLabel("");
    await loadEndpoints(evmChainId);
  }

  async function onAddEndpoint(evmChainId: number, customUrl?: string, customLabel?: string) {
    const urlToUse = (customUrl ?? newUrl).trim();
    const labelToUse = (customLabel ?? newLabel).trim();
    if (!urlToUse) return;
    setErr(null);
    try {
      await ipc("rpc_endpoint_add", {
        chainId: evmChainId,
        url: urlToUse,
        label: labelToUse || null,
      });
      if (!customUrl) {
        setNewUrl("");
        setNewLabel("");
      }
      await loadEndpoints(evmChainId);
      await load();
      pushToast("RPC endpoint added", "ok");
    } catch (e) {
      setErr(String(e));
    }
  }

  async function onDeleteEndpoint(id: number, evmChainId: number) {
    try {
      await ipc("rpc_endpoint_delete", { id });
      await loadEndpoints(evmChainId);
    } catch (e) {
      setErr(String(e));
    }
  }

  async function onToggleEndpoint(row: RpcEndpointRow) {
    try {
      await ipc("rpc_endpoint_set_enabled", { id: row.id, enabled: !row.enabled });
      await loadEndpoints(row.chain_id);
    } catch (e) {
      setErr(String(e));
    }
  }

  async function onProbeEndpoint(row: RpcEndpointRow) {
    setProbing(row.id);
    try {
      const res = await ipc<RpcHealthProbeResult>("rpc_endpoint_probe", { id: row.id });
      await loadEndpoints(row.chain_id);
      if (!res.eth_call_ok || res.error) {
        setErr(res.error ?? `Endpoint probe failed on ${row.url}`);
      } else {
        setErr(null);
      }
    } catch (e) {
      setErr(String(e));
    } finally {
      setProbing(null);
    }
  }

  async function onProbeAllEndpoints(evmChainId: number) {
    const rows = endpoints[evmChainId] ?? [];
    for (const ep of rows) {
      await onProbeEndpoint(ep);
    }
  }

  return (
    <div className="p-6">
      <PageHeader
        suite="Infrastructure"
        title="Chains & RPC"
        subtitle="Network endpoints, multi-RPC failover pools, and {key} provider templates for all on-chain operations"
        action={
          <div className="flex gap-2">
            <button
              onClick={() => void onTestAll()}
              disabled={testingAll}
              className="flex items-center gap-1.5 rounded-lg border border-line bg-card px-3 py-2 text-[13px] text-fg hover:border-accent/50 disabled:opacity-50"
            >
              <PlugZap className={cn("h-4 w-4 text-accent", testingAll && "animate-pulse")} />
              {testingAll ? "Testing all…" : "Test all enabled"}
            </button>
            <button
              onClick={openAdd}
              className="flex items-center gap-1.5 rounded-lg bg-fg px-3.5 py-2 text-[13px] font-semibold text-bg hover:opacity-90"
            >
              <Plus className="h-4 w-4" /> Add / Restore Chain
            </button>
          </div>
        }
      />

      {showForm ? (
        <form
          onSubmit={onSave}
          className="mb-5 space-y-3 rounded-[14px] border border-line bg-card p-4"
        >
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-line pb-2.5">
            <div className="text-[13px] font-semibold text-fg">
              {editId ? "Edit Network Configuration" : "Add or Restore EVM Network"}
            </div>
            <div className="flex flex-wrap items-center gap-1">
              <span className="mr-1 text-[11px] text-muted">Quick presets:</span>
              {CHAIN_PRESETS.map((p) => (
                <button
                  key={p.chainId}
                  type="button"
                  onClick={() => {
                    setForm({
                      name: p.name,
                      chainId: String(p.chainId),
                      rpcUrl: p.rpcUrl,
                      symbol: p.symbol,
                      explorer: p.explorer,
                      enabled: true,
                    });
                    setFormProbe(null);
                  }}
                  className="rounded-md border border-line bg-bg px-2 py-0.5 font-mono text-[10.5px] text-muted hover:border-accent/50 hover:text-fg"
                >
                  {p.name}
                </button>
              ))}
            </div>
          </div>

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-4">
            <label className="flex flex-col gap-1 text-[11px] text-muted sm:col-span-2">
              Network Name
              <input
                placeholder="e.g. Ethereum, Base, ApeChain"
                value={form.name}
                onChange={(e) => setForm({ ...form, name: e.target.value })}
                className="rounded-lg border border-line bg-bg px-3 py-2 text-[13px] text-fg outline-none focus:border-accent"
              />
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-muted">
              Chain ID
              <input
                placeholder="e.g. 1, 8453, 33139"
                value={form.chainId}
                onChange={(e) => setForm({ ...form, chainId: e.target.value })}
                className="rounded-lg border border-line bg-bg px-3 py-2 font-mono text-[13px] text-fg outline-none focus:border-accent"
              />
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-muted">
              Native Symbol
              <input
                placeholder="ETH"
                value={form.symbol}
                onChange={(e) => setForm({ ...form, symbol: e.target.value })}
                className="rounded-lg border border-line bg-bg px-3 py-2 font-mono text-[13px] text-fg outline-none focus:border-accent"
              />
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-muted sm:col-span-3">
              Default / Fallback RPC URL (comma-separated or {"{key}"} template supported)
              <div className="flex gap-2">
                <input
                  placeholder="https://ethereum-rpc.publicnode.com"
                  value={form.rpcUrl}
                  onChange={(e) => {
                    setForm({ ...form, rpcUrl: e.target.value });
                    setFormProbe(null);
                  }}
                  className="flex-1 rounded-lg border border-line bg-bg px-3 py-2 font-mono text-[12.5px] text-fg outline-none focus:border-accent"
                />
                <button
                  type="button"
                  onClick={() => void onProbeFormUrl()}
                  disabled={!form.rpcUrl.trim() || probingForm}
                  className="rounded-lg border border-line bg-bg px-3 py-2 text-[12px] font-medium text-accent hover:border-accent/50 disabled:opacity-40"
                >
                  {probingForm ? "Probing…" : "Probe URL"}
                </button>
              </div>
            </label>
            <label className="flex flex-col gap-1 text-[11px] text-muted">
              Block Explorer URL
              <input
                placeholder="https://etherscan.io"
                value={form.explorer}
                onChange={(e) => setForm({ ...form, explorer: e.target.value })}
                className="rounded-lg border border-line bg-bg px-3 py-2 font-mono text-[12.5px] text-fg outline-none focus:border-accent"
              />
            </label>
          </div>

          {formProbe ? (
            <div
              className={cn(
                "flex items-center justify-between rounded-lg border px-3 py-2 text-[12px]",
                formProbe.eth_call_ok && !formProbe.error
                  ? "border-ok/30 bg-ok/10 text-ok"
                  : "border-danger/30 bg-danger/10 text-danger",
              )}
            >
              <div className="flex items-center gap-2 font-mono">
                {formProbe.eth_call_ok && !formProbe.error ? (
                  <CheckCircle2 className="h-4 w-4" />
                ) : (
                  <XCircle className="h-4 w-4" />
                )}
                <span>
                  {formProbe.error
                    ? formProbe.error
                    : `Chain ID ${formProbe.chain_id ?? "?"} · Block #${formProbe.block_number?.toLocaleString() ?? "?"} · eth_call OK`}
                </span>
              </div>
              <span className="font-mono text-[11px]">{formProbe.latency_ms} ms</span>
            </div>
          ) : null}

          <div className="flex items-center justify-between pt-1">
            <label className="flex items-center gap-2 text-[12px] text-muted">
              <Switch
                checked={form.enabled}
                onChange={(v) => setForm({ ...form, enabled: v })}
                label="Enable chain"
              />
              <span>Active in chain selectors & live portfolio</span>
            </label>
            <div className="flex gap-2">
              <button
                type="button"
                onClick={resetForm}
                className="rounded-lg border border-line bg-bg px-3.5 py-2 text-[12.5px] text-muted hover:text-fg"
              >
                Cancel
              </button>
              <button
                type="submit"
                disabled={!form.name || !form.chainId || !form.rpcUrl}
                className="rounded-lg bg-accent px-4 py-2 text-[12.5px] font-semibold text-white disabled:opacity-40"
              >
                {editId ? "Update Chain" : "Save Chain"}
              </button>
            </div>
          </div>
        </form>
      ) : null}

      {err ? (
        <div className="mb-4 flex items-center justify-between rounded-lg border border-danger/30 bg-danger/10 px-4 py-2.5 text-[12px] text-danger">
          <span>{err}</span>
          <button
            onClick={() => setErr(null)}
            className="ml-3 text-[11px] underline hover:opacity-80"
          >
            Dismiss
          </button>
        </div>
      ) : null}

      <div className="overflow-hidden rounded-[14px] border border-line bg-card">
        <div className="grid grid-cols-[1.3fr_85px_1.4fr_120px_130px_190px] gap-2 border-b border-line px-4 py-2.5 font-mono text-[9.5px] font-semibold uppercase tracking-[0.1em] text-muted">
          <div>Network</div>
          <div>Chain ID</div>
          <div>Primary / Fallback RPC</div>
          <div>Status</div>
          <div>Block & Latency</div>
          <div className="text-right">Actions</div>
        </div>
        {chains.length === 0 ? (
          <EmptyState
            icon={<Network className="h-8 w-8" />}
            title="No chains configured"
            description="Add a custom RPC endpoint or choose from the presets above."
          />
        ) : (
          chains.map((c) => {
            const t = tests[c.id];
            const isExpanded = expandedChainId === c.chain_id;
            const chainEndpoints = endpoints[c.chain_id] ?? [];
            const templates = PROVIDER_TEMPLATES[c.chain_id] ?? [];

            return (
              <Fragment key={c.id}>
                <div
                  className={cn(
                    "grid grid-cols-[1.3fr_85px_1.4fr_120px_130px_190px] items-center gap-2 border-b border-line/60 px-4 py-3 text-[13px] last:border-0 hover:bg-line/25",
                    c.enabled === 0 && "opacity-55",
                  )}
                >
                  <div className="flex min-w-0 items-center gap-2.5">
                    <Switch
                      checked={c.enabled !== 0}
                      onChange={() => void onToggleChainEnabled(c)}
                      label={`Enable ${c.name}`}
                    />
                    <div className="min-w-0">
                      <div className="flex items-center gap-1.5 font-medium text-fg">
                        <span className="truncate">{c.name}</span>
                        <span className="rounded border border-line bg-bg px-1.5 py-0.2 font-mono text-[10px] text-muted">
                          {c.symbol}
                        </span>
                      </div>
                      {c.explorer ? (
                        <a
                          href={c.explorer}
                          target="_blank"
                          rel="noreferrer"
                          className="inline-flex items-center gap-1 font-mono text-[10.5px] text-muted hover:text-accent"
                        >
                          {c.explorer.replace(/^https?:\/\//, "")}
                          <ExternalLink className="h-2.5 w-2.5" />
                        </a>
                      ) : null}
                    </div>
                  </div>

                  <div className="font-mono text-[12px] tabular-nums text-muted">
                    {c.chain_id}
                  </div>

                  <div className="min-w-0">
                    <div
                      className="truncate font-mono text-[11.5px] text-muted"
                      title={c.rpc_url}
                    >
                      {c.rpc_url}
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center gap-1.5 text-[12px]">
                    {testing === c.id ? (
                      <span className="font-mono text-[11px] text-accent">Testing…</span>
                    ) : t ? (
                      <>
                        <StatusDot ok={t.ok} />
                        <span className={t.ok ? "font-medium text-ok" : "font-medium text-danger"}>
                          {t.ok ? "Healthy" : "Failed"}
                        </span>
                        {t.eth_call_ok === false && (
                          <span
                            className="rounded bg-warn/15 px-1.5 py-0.5 font-mono text-[10px] text-warn"
                            title="This RPC cannot execute eth_call — contract calls will fail."
                          >
                            no eth_call
                          </span>
                        )}
                      </>
                    ) : (
                      <span className="font-mono text-[11px] text-muted">Untested</span>
                    )}
                  </div>

                  <div
                    className="font-mono text-[11px] tabular-nums text-muted"
                    title={t?.error ?? undefined}
                  >
                    {testing === c.id ? (
                      "…"
                    ) : t ? (
                      <div>
                        <div className={cn(t.ok ? "text-fg" : "text-danger")}>
                          {t.latency_ms != null ? `${t.latency_ms} ms` : "—"}
                        </div>
                        {t.block_number != null ? (
                          <div className="text-[10px] text-muted">
                            #{t.block_number.toLocaleString()}
                          </div>
                        ) : t.error ? (
                          <div className="truncate text-[10px] text-danger" title={t.error}>
                            {t.error}
                          </div>
                        ) : null}
                      </div>
                    ) : (
                      "—"
                    )}
                  </div>

                  <div className="flex items-center justify-end gap-1">
                    <button
                      onClick={() => void toggleEndpoints(c.chain_id)}
                      className={cn(
                        "flex items-center gap-1 rounded-md border px-2 py-1 text-[11px] font-medium transition-colors",
                        isExpanded
                          ? "border-accent/50 bg-accent/10 text-accent"
                          : "border-line bg-bg text-muted hover:text-fg",
                      )}
                    >
                      {isExpanded ? (
                        <ChevronDown className="h-3 w-3" />
                      ) : (
                        <ChevronRight className="h-3 w-3" />
                      )}
                      Pool
                    </button>
                    <button
                      onClick={() => void onTest(c.id)}
                      disabled={testing === c.id}
                      className="rounded-md border border-line bg-bg px-2 py-1 text-[11px] font-medium text-accent hover:border-accent/40 disabled:opacity-40"
                    >
                      Test
                    </button>
                    <button
                      onClick={() => startEdit(c)}
                      className="rounded-md px-2 py-1 text-[11px] text-muted hover:bg-line hover:text-fg"
                    >
                      Edit
                    </button>
                    <button
                      onClick={() => void onDelete(c.id)}
                      className="rounded-md p-1 text-muted hover:bg-line hover:text-danger"
                      title="Delete chain"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </button>
                  </div>
                </div>

                {isExpanded ? (
                  <div className="border-b border-line/60 bg-bg/50 px-5 py-3.5 space-y-3">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div>
                        <div className="text-[12px] font-semibold text-fg">
                          RPC Failover Pool — {c.name} (Chain {c.chain_id})
                        </div>
                        <div className="text-[11px] text-muted">
                          Endpoints below are tried first in priority order. You can use{" "}
                          <code className="rounded bg-card px-1 py-0.5 font-mono text-[10.5px] text-accent">
                            {"{key}"}
                          </code>{" "}
                          placeholders (auto-filled from API Settings for Alchemy / Ankr / Infura).
                        </div>
                      </div>
                      {chainEndpoints.length > 0 ? (
                        <button
                          onClick={() => void onProbeAllEndpoints(c.chain_id)}
                          className="flex items-center gap-1 rounded-md border border-line bg-card px-2.5 py-1 text-[11px] text-fg hover:border-accent/50"
                        >
                          <RefreshCw className="h-3 w-3" /> Probe all ({chainEndpoints.length})
                        </button>
                      ) : null}
                    </div>

                    {templates.length > 0 ? (
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="text-[11px] text-muted">1-click provider templates:</span>
                        {templates.map((tpl) => (
                          <button
                            key={tpl.label}
                            type="button"
                            onClick={() => void onAddEndpoint(c.chain_id, tpl.url, tpl.label)}
                            className="inline-flex items-center gap-1 rounded-md border border-line bg-card px-2 py-1 font-mono text-[10.5px] text-muted hover:border-accent/50 hover:text-fg"
                          >
                            <Plus className="h-2.5 w-2.5 text-accent" />
                            {tpl.label}
                          </button>
                        ))}
                      </div>
                    ) : null}

                    <div className="flex flex-wrap items-center gap-2">
                      <input
                        placeholder="https://eth-mainnet.g.alchemy.com/v2/{key} or custom RPC URL"
                        value={newUrl}
                        onChange={(e) => setNewUrl(e.target.value)}
                        className="min-w-[260px] flex-1 rounded-lg border border-line bg-card px-3 py-1.5 font-mono text-[12px] text-fg outline-none focus:border-accent"
                      />
                      <input
                        placeholder="Label (e.g. Alchemy Primary)"
                        value={newLabel}
                        onChange={(e) => setNewLabel(e.target.value)}
                        className="w-44 rounded-lg border border-line bg-card px-3 py-1.5 text-[12px] text-fg outline-none focus:border-accent"
                      />
                      <button
                        onClick={() => void onAddEndpoint(c.chain_id)}
                        disabled={!newUrl.trim()}
                        className="rounded-lg bg-accent px-3.5 py-1.5 text-[12px] font-semibold text-white disabled:opacity-40"
                      >
                        Add Endpoint
                      </button>
                    </div>

                    {chainEndpoints.length === 0 ? (
                      <div className="rounded-lg border border-dashed border-line px-3 py-2.5 text-[12px] text-muted">
                        No extra endpoints registered for {c.name}. Active Alchemy / Ankr keys in{" "}
                        <span className="text-fg">API Settings</span> and the chain&apos;s default RPC (
                        <span className="font-mono text-[11px]">{c.rpc_url}</span>) are used automatically.
                      </div>
                    ) : (
                      <div className="divide-y divide-line/50 rounded-xl border border-line bg-card">
                        {chainEndpoints.map((ep, idx) => (
                          <div
                            key={ep.id}
                            className="flex items-center justify-between gap-3 px-3.5 py-2 text-[12px]"
                          >
                            <div className="flex min-w-0 items-center gap-2.5">
                              <span className="w-5 font-mono text-[10.5px] text-muted">
                                {String(idx + 1).padStart(2, "0")}
                              </span>
                              {ep.last_ok == null ? (
                                <span className="w-2 text-center text-[10px] text-muted">•</span>
                              ) : (
                                <StatusDot ok={ep.last_ok} />
                              )}
                              <span
                                className={cn(
                                  "truncate font-mono text-[11.5px]",
                                  ep.enabled ? "text-fg" : "text-muted line-through",
                                )}
                                title={ep.url}
                              >
                                {ep.url}
                              </span>
                              {ep.label ? (
                                <span className="rounded border border-line bg-bg px-1.5 py-0.5 text-[10.5px] text-muted">
                                  {ep.label}
                                </span>
                              ) : null}
                              {ep.last_latency_ms != null ? (
                                <span
                                  className={cn(
                                    "font-mono text-[11px]",
                                    ep.last_ok ? "text-ok" : "text-danger",
                                  )}
                                >
                                  {ep.last_latency_ms} ms
                                </span>
                              ) : null}
                              {!ep.enabled ? (
                                <span className="rounded bg-danger/15 px-1.5 py-0.5 font-mono text-[10px] uppercase text-danger">
                                  disabled
                                </span>
                              ) : null}
                            </div>
                            <div className="flex shrink-0 items-center gap-1">
                              <button
                                onClick={() => void onProbeEndpoint(ep)}
                                disabled={probing === ep.id}
                                className="rounded-md border border-line bg-bg px-2 py-1 text-[11px] text-accent hover:border-accent/40 disabled:opacity-40"
                              >
                                {probing === ep.id ? "Probing…" : "Probe"}
                              </button>
                              <button
                                onClick={() => void onToggleEndpoint(ep)}
                                className="rounded-md px-2 py-1 text-[11px] text-muted hover:bg-line hover:text-fg"
                              >
                                {ep.enabled ? "Disable" : "Enable"}
                              </button>
                              <button
                                onClick={() => void onDeleteEndpoint(ep.id, c.chain_id)}
                                className="rounded-md p-1 text-muted hover:bg-line hover:text-danger"
                              >
                                <Trash2 className="h-3.5 w-3.5" />
                              </button>
                            </div>
                          </div>
                        ))}
                      </div>
                    )}
                  </div>
                ) : null}
              </Fragment>
            );
          })
        )}
      </div>

      <div className="mt-3 flex items-center justify-between font-mono text-[10px] uppercase tracking-[0.1em] text-muted">
        <span>
          {chains.filter((c) => c.enabled !== 0).length} ENABLED · {chains.length} TOTAL NETWORKS
        </span>
        <span>AUTO-EXPANDS ALCHEMY / ANKR / INFURA KEYS FROM API SETTINGS</span>
      </div>
    </div>
  );
}
