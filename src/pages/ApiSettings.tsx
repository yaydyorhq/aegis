import { useCallback, useEffect, useMemo, useState, type FormEvent } from "react";
import {
  ArrowDown,
  ArrowUp,
  CheckCircle2,
  KeyRound,
  Lock,
  Plus,
  RefreshCw,
  ShieldCheck,
  Trash2,
  XCircle,
  Zap,
} from "lucide-react";
import { ipc } from "../lib/ipc";
import type { CredentialProbeResult } from "../lib/types";
import { EmptyState, PageHeader, StatusDot, pushToast } from "../components/ui";
import { cn } from "../lib/utils";
import { useVaultStore } from "../store/app";

interface CredentialRow {
  id: number;
  provider: string;
  label: string;
  masked: string;
  base_url: string | null;
  enabled: boolean;
  sort: number;
  created_at: number;
  last_used_at: number | null;
  last_error: string | null;
}

interface ProviderDef {
  id: string;
  name: string;
  badge: string;
  group: "Data APIs" | "RPC Providers";
  description: string;
  defaultBaseUrl: string;
  supportedChains?: string[];
}

const PROVIDERS: ProviderDef[] = [
  {
    id: "opensea",
    name: "OpenSea",
    badge: "OS",
    group: "Data APIs",
    description:
      "Used for NFT Portfolio sync, Rarity enrichment, Seaport Bulk Sell listings, Instant Sell collection offers, and Collection PnL floor prices. Multiple keys rotate automatically on rate limits.",
    defaultBaseUrl: "https://api.opensea.io",
  },
  {
    id: "coinmarketcap",
    name: "CoinMarketCap",
    badge: "CMC",
    group: "Data APIs",
    description:
      "Used for live ETH/USDT spot quotes on PnL pages and shareable PnL Cards (with automatic Coinbase spot fallback when unconfigured).",
    defaultBaseUrl: "https://pro-api.coinmarketcap.com",
  },
  {
    id: "etherscan",
    name: "Etherscan V2",
    badge: "ES",
    group: "Data APIs",
    description:
      "Used for contract ABI inspection, verified source lookup, and wallet transaction history across EVM chains.",
    defaultBaseUrl: "https://api.etherscan.io/v2/api",
  },
  {
    id: "alchemy",
    name: "Alchemy RPC",
    badge: "AL",
    group: "RPC Providers",
    description:
      "Automatically expands {key} RPC endpoints across Ethereum, Base, Robinhood Chain, ApeChain, BNB Chain, and Sepolia.",
    defaultBaseUrl: "https://eth-mainnet.g.alchemy.com/v2/{key}",
    supportedChains: ["Ethereum", "Base", "Robinhood Chain", "ApeChain", "BNB Chain", "Sepolia"],
  },
  {
    id: "ankr",
    name: "Ankr RPC",
    badge: "AN",
    group: "RPC Providers",
    description:
      "Automatically expands {key} RPC endpoints for Ethereum, Base, Robinhood Chain, BNB Chain, and Sepolia.",
    defaultBaseUrl: "https://rpc.ankr.com/eth/{key}",
    supportedChains: ["Ethereum", "Base", "Robinhood Chain", "BNB Chain", "Sepolia"],
  },
  {
    id: "infura",
    name: "Infura RPC",
    badge: "IN",
    group: "RPC Providers",
    description:
      "Automatically expands {key} RPC endpoints for Ethereum, Base, and Sepolia.",
    defaultBaseUrl: "https://mainnet.infura.io/v3/{key}",
    supportedChains: ["Ethereum", "Base", "Sepolia"],
  },
  {
    id: "custom",
    name: "Custom Provider",
    badge: "CU",
    group: "RPC Providers",
    description:
      "Base URL required. Aegis only inserts {key} into RPC endpoints with the same scheme, host and port.",
    defaultBaseUrl: "",
  },
];

function when(ms: number | null): string {
  if (!ms) return "never";
  const d = new Date(ms);
  return d.toLocaleString();
}

export function ApiSettingsPage() {
  const unlocked = useVaultStore((s) => s.status?.unlocked ?? false);
  const initialized = useVaultStore((s) => s.status?.initialized ?? false);
  const unlockVault = useVaultStore((s) => s.unlock);
  const refreshVault = useVaultStore((s) => s.refresh);

  const [keys, setKeys] = useState<CredentialRow[]>([]);
  const [selectedProvider, setSelectedProvider] = useState<string>("opensea");
  const [label, setLabel] = useState("");
  const [key, setKey] = useState("");
  const [baseUrl, setBaseUrl] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [probingIds, setProbingIds] = useState<Set<number>>(new Set());
  const [testingAll, setTestingAll] = useState(false);
  const [probes, setProbes] = useState<Record<number, CredentialProbeResult>>({});
  const [unlockPwd, setUnlockPwd] = useState("");
  const [unlocking, setUnlocking] = useState(false);

  const load = useCallback(async () => {
    try {
      const rows = await ipc<CredentialRow[]>("credential_list");
      setKeys(rows);
      setErr(null);
    } catch (e) {
      setErr(String(e));
    }
  }, []);

  useEffect(() => {
    void refreshVault();
  }, [refreshVault]);

  useEffect(() => {
    void load();
  }, [load, unlocked]);

  const activeDef = useMemo(
    () => PROVIDERS.find((p) => p.id === selectedProvider) ?? PROVIDERS[0],
    [selectedProvider],
  );

  const providerKeys = useMemo(
    () => keys.filter((k) => k.provider === selectedProvider),
    [keys, selectedProvider],
  );

  const countsByProvider = useMemo(() => {
    const map = new Map<string, { total: number; enabled: number }>();
    for (const k of keys) {
      const cur = map.get(k.provider) ?? { total: 0, enabled: 0 };
      cur.total += 1;
      if (k.enabled) cur.enabled += 1;
      map.set(k.provider, cur);
    }
    return map;
  }, [keys]);

  async function onUnlockInline(e: FormEvent) {
    e.preventDefault();
    if (!unlockPwd) return;
    setUnlocking(true);
    setErr(null);
    try {
      await unlockVault(unlockPwd);
      setUnlockPwd("");
      await load();
      pushToast("Vault unlocked", "ok");
    } catch (e2) {
      setErr(String(e2));
    } finally {
      setUnlocking(false);
    }
  }

  async function onSave(e: FormEvent) {
    e.preventDefault();
    if (!key.trim()) return;
    if (selectedProvider === "custom" && !baseUrl.trim()) {
      setErr("Enter the Base URL for your custom RPC.");
      return;
    }
    setErr(null);
    setBusy(true);
    try {
      const added = await ipc<CredentialRow>("credential_add", {
        provider: selectedProvider,
        key: key.trim(),
        label: label.trim() || null,
        baseUrl: baseUrl.trim() || null,
      });
      setKey("");
      setLabel("");
      setBaseUrl("");
      await load();
      pushToast(`Added ${activeDef.name} key`, "ok");
      // Automatically probe the newly added key so the user gets immediate feedback
      void onProbeKey(added.id);
    } catch (e2) {
      setErr(String(e2));
    } finally {
      setBusy(false);
    }
  }

  async function onToggle(row: CredentialRow) {
    setErr(null);
    try {
      await ipc("credential_set_enabled", { id: row.id, enabled: !row.enabled });
      await load();
    } catch (e) {
      setErr(String(e));
    }
  }

  async function onDelete(id: number) {
    setErr(null);
    try {
      await ipc("credential_delete", { id });
      await load();
      pushToast("Credential removed", "ok");
    } catch (e) {
      setErr(String(e));
    }
  }

  async function onReorder(id: number, direction: "up" | "down") {
    setErr(null);
    try {
      await ipc("credential_reorder", { id, direction });
      await load();
    } catch (e) {
      setErr(String(e));
    }
  }

  async function onProbeKey(id: number) {
    setProbingIds((prev) => new Set(prev).add(id));
    try {
      const res = await ipc<CredentialProbeResult>("credential_probe", { id });
      setProbes((prev) => ({ ...prev, [id]: res }));
      await load();
    } catch (e) {
      setErr(String(e));
    } finally {
      setProbingIds((prev) => {
        const next = new Set(prev);
        next.delete(id);
        return next;
      });
    }
  }

  async function onTestAllProviderKeys() {
    if (providerKeys.length === 0) return;
    setTestingAll(true);
    try {
      for (const k of providerKeys) {
        await onProbeKey(k.id);
      }
    } finally {
      setTestingAll(false);
    }
  }

  return (
    <div className="p-6">
      <PageHeader
        suite="Infrastructure"
        title="Connections & API Keys"
        subtitle="Encrypted provider credentials with automatic key rotation, failover priority, and live health probing"
      />

      {!unlocked ? (
        <form
          onSubmit={onUnlockInline}
          className="mb-5 flex flex-wrap items-center justify-between gap-3 rounded-[14px] border border-warn/40 bg-warn/10 px-4 py-3"
        >
          <div className="flex items-center gap-2.5 text-[12.5px] text-warn">
            <Lock className="h-4 w-4 shrink-0" />
            <span>
              {initialized
                ? "Vault is currently locked. Unlock your vault to view, add, or test encrypted API keys."
                : "Vault is not initialized yet. Set a master password to encrypt your API keys."}
            </span>
          </div>
          <div className="flex items-center gap-2">
            <input
              type="password"
              placeholder={initialized ? "Vault password…" : "New vault password…"}
              value={unlockPwd}
              onChange={(e) => setUnlockPwd(e.target.value)}
              className="w-48 rounded-lg border border-line bg-bg px-3 py-1.5 text-[12.5px] text-fg outline-none focus:border-accent"
            />
            <button
              type="submit"
              disabled={!unlockPwd || unlocking}
              className="rounded-lg bg-accent px-3.5 py-1.5 text-[12.5px] font-semibold text-white disabled:opacity-40"
            >
              {unlocking ? "Unlocking…" : "Unlock Vault"}
            </button>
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

      <div className="grid grid-cols-1 gap-5 xl:grid-cols-[310px_1fr]">
        {/* Left Connections List (Velox Style) */}
        <div className="overflow-hidden rounded-[14px] border border-line bg-card">
          <div className="flex h-11 items-center justify-between border-b border-line px-4">
            <span className="text-[12.5px] font-semibold text-fg">Connections</span>
            <span className="font-mono text-[10.5px] text-muted">
              {keys.filter((k) => k.enabled).length} active keys
            </span>
          </div>

          {(["Data APIs", "RPC Providers"] as const).map((groupName) => {
            const groupItems = PROVIDERS.filter((p) => p.group === groupName);
            return (
              <div key={groupName}>
                <div className="border-b border-line/50 bg-bg/40 px-3.5 py-2 font-mono text-[10px] font-semibold uppercase tracking-[0.08em] text-muted">
                  {groupName}
                </div>
                {groupItems.map((p) => {
                  const stat = countsByProvider.get(p.id) ?? { total: 0, enabled: 0 };
                  const isSelected = selectedProvider === p.id;
                  const configured = stat.enabled > 0;
                  return (
                    <button
                      key={p.id}
                      type="button"
                      onClick={() => {
                        setSelectedProvider(p.id);
                        setErr(null);
                      }}
                      className={cn(
                        "flex w-full items-center gap-3 border-b border-line/50 border-l-2 px-3.5 py-3 text-left transition-colors",
                        isSelected
                          ? "border-l-accent bg-accent/10"
                          : "border-l-transparent hover:bg-line/30",
                      )}
                    >
                      <div
                        className={cn(
                          "flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border font-mono text-[11px] font-bold",
                          isSelected
                            ? "border-accent/50 bg-accent/15 text-accent"
                            : "border-line bg-bg text-muted",
                        )}
                      >
                        {p.badge}
                      </div>
                      <div className="min-w-0 flex-1">
                        <div className="truncate text-[12.5px] font-semibold text-fg">
                          {p.name}
                        </div>
                        <div className="truncate font-mono text-[11px] text-muted">
                          {stat.total === 0
                            ? "No keys"
                            : `${stat.enabled}/${stat.total} key${stat.total === 1 ? "" : "s"} active`}
                        </div>
                      </div>
                      <StatusDot ok={configured} />
                    </button>
                  );
                })}
              </div>
            );
          })}
        </div>

        {/* Right Connection Detail Pane */}
        <div className="flex flex-col overflow-hidden rounded-[14px] border border-line bg-card">
          {/* Header */}
          <div className="flex flex-wrap items-center justify-between gap-3 border-b border-line px-5 py-3.5">
            <div className="flex items-center gap-3">
              <div className="flex h-9 w-9 items-center justify-center rounded-lg border border-accent/40 bg-accent/10 font-mono text-[12px] font-bold text-accent">
                {activeDef.badge}
              </div>
              <div>
                <div className="flex items-center gap-2">
                  <h2 className="text-[15px] font-semibold text-fg">{activeDef.name}</h2>
                  <span className="rounded border border-line bg-bg px-1.5 py-0.5 font-mono text-[10px] uppercase text-muted">
                    {activeDef.group}
                  </span>
                </div>
                <div className="font-mono text-[11px] text-muted">
                  {providerKeys.length === 0
                    ? "Not configured"
                    : `${providerKeys.filter((k) => k.enabled).length} enabled · auto-fallback rotation active`}
                </div>
              </div>
            </div>

            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={() => void onTestAllProviderKeys()}
                disabled={testingAll || providerKeys.length === 0 || !unlocked}
                className="flex items-center gap-1.5 rounded-lg border border-line bg-bg px-3 py-1.5 text-[12px] font-medium text-fg hover:border-accent/50 disabled:opacity-40"
              >
                <RefreshCw className={cn("h-3.5 w-3.5 text-accent", testingAll && "animate-spin")} />
                {testingAll ? "Testing keys…" : "Test all keys"}
              </button>
            </div>
          </div>

          <div className="space-y-5 p-5">
            {/* Provider info banner */}
            <div className="rounded-xl border border-line bg-bg/60 p-3.5 text-[12px] leading-relaxed text-muted">
              <div>{activeDef.description}</div>
              {activeDef.supportedChains && activeDef.supportedChains.length > 0 ? (
                <div className="mt-2 flex flex-wrap items-center gap-1.5">
                  <span className="font-mono text-[10.5px] uppercase text-fg">
                    Auto-expanded chains:
                  </span>
                  {activeDef.supportedChains.map((ch) => (
                    <span
                      key={ch}
                      className="rounded border border-line bg-card px-2 py-0.5 font-mono text-[10.5px] text-fg"
                    >
                      {ch}
                    </span>
                  ))}
                </div>
              ) : null}
            </div>

            {/* Add Key Form */}
            <form
              onSubmit={onSave}
              className="space-y-2.5 rounded-xl border border-line bg-bg/40 p-3.5"
            >
              <div className="flex items-center justify-between">
                <span className="text-[12px] font-semibold text-fg">
                  Add {activeDef.name} Key
                </span>
                <span className="flex items-center gap-1 font-mono text-[10.5px] text-muted">
                  <ShieldCheck className="h-3.5 w-3.5 text-ok" /> AES-256-GCM Encrypted
                </span>
              </div>
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-12">
                <input
                  type="password"
                  placeholder={`Paste ${activeDef.name} API key…`}
                  value={key}
                  onChange={(e) => setKey(e.target.value)}
                  disabled={!unlocked}
                  className="rounded-lg border border-line bg-card px-3 py-2 font-mono text-[12.5px] text-fg outline-none focus:border-accent disabled:opacity-50 sm:col-span-5"
                />
                <input
                  placeholder="Label (e.g. Primary / Key #2)"
                  value={label}
                  onChange={(e) => setLabel(e.target.value)}
                  disabled={!unlocked}
                  className="rounded-lg border border-line bg-card px-3 py-2 text-[12.5px] text-fg outline-none focus:border-accent disabled:opacity-50 sm:col-span-3"
                />
                <input
                  placeholder={
                    selectedProvider === "custom"
                      ? "Base URL (required)"
                      : activeDef.defaultBaseUrl
                      ? `Base URL (${activeDef.defaultBaseUrl})`
                      : "Base URL (optional)"
                  }
                  value={baseUrl}
                  required={selectedProvider === "custom"}
                  aria-label="Base URL"
                  onChange={(e) => setBaseUrl(e.target.value)}
                  disabled={!unlocked}
                  className="rounded-lg border border-line bg-card px-3 py-2 font-mono text-[11.5px] text-fg outline-none focus:border-accent disabled:opacity-50 sm:col-span-4"
                />
              </div>
              <div className="flex justify-end">
                <button
                  type="submit"
                  disabled={!key.trim() || busy || !unlocked || (selectedProvider === "custom" && !baseUrl.trim())}
                  className="flex items-center gap-1.5 rounded-lg bg-accent px-4 py-2 text-[12.5px] font-semibold text-white hover:opacity-90 disabled:opacity-40"
                >
                  <Plus className="h-4 w-4" />
                  {busy ? "Encrypting…" : `Add ${activeDef.name} Key`}
                </button>
              </div>
            </form>

            {/* Key Pool List */}
            <div>
              <div className="mb-2 flex items-center justify-between">
                <div className="flex items-center gap-2">
                  <span className="text-[12.5px] font-semibold text-fg">
                    Key Pool & Priority Order
                  </span>
                  <span className="rounded-full border border-line bg-bg px-2 py-0.5 font-mono text-[11px] text-muted">
                    {providerKeys.length}
                  </span>
                </div>
                <span className="font-mono text-[10.5px] text-muted">
                  Keys are tried top-to-bottom; failed/429 keys automatically rotate
                </span>
              </div>

              {providerKeys.length === 0 ? (
                <div className="rounded-xl border border-dashed border-line bg-bg/30 py-6">
                  <EmptyState
                    icon={<KeyRound className="h-7 w-7" />}
                    title={`No ${activeDef.name} keys configured`}
                    description={`Add an API key above to enable ${activeDef.name}.`}
                  />
                </div>
              ) : (
                <div className="divide-y divide-line/60 overflow-hidden rounded-xl border border-line bg-bg/40">
                  {providerKeys.map((k, idx) => {
                    const probe = probes[k.id];
                    const isProbing = probingIds.has(k.id);
                    return (
                      <div
                        key={k.id}
                        className={cn(
                          "flex flex-wrap items-center justify-between gap-3 px-4 py-3 text-[13px]",
                          !k.enabled && "opacity-55",
                        )}
                      >
                        <div className="flex min-w-0 items-center gap-2.5">
                          <div className="flex flex-col gap-0.5">
                            <button
                              type="button"
                              disabled={idx === 0}
                              onClick={() => void onReorder(k.id, "up")}
                              className="rounded p-0.5 text-muted hover:bg-line hover:text-fg disabled:opacity-25"
                              title="Move up in priority"
                            >
                              <ArrowUp className="h-3 w-3" />
                            </button>
                            <button
                              type="button"
                              disabled={idx === providerKeys.length - 1}
                              onClick={() => void onReorder(k.id, "down")}
                              className="rounded p-0.5 text-muted hover:bg-line hover:text-fg disabled:opacity-25"
                              title="Move down in priority"
                            >
                              <ArrowDown className="h-3 w-3" />
                            </button>
                          </div>

                          <span className="w-5 font-mono text-[11px] tabular-nums text-muted">
                            {String(idx + 1).padStart(2, "0")}
                          </span>

                          <div className="min-w-0">
                            <div className="flex flex-wrap items-center gap-2">
                              <span className="font-mono text-[12.5px] font-semibold text-fg">
                                {k.masked}
                              </span>
                              {k.label ? (
                                <span className="rounded border border-line bg-card px-1.5 py-0.5 text-[11px] text-fg">
                                  {k.label}
                                </span>
                              ) : null}
                              {idx === 0 && k.enabled ? (
                                <span className="rounded border border-accent/40 bg-accent/10 px-1.5 py-0.5 font-mono text-[10px] uppercase text-accent">
                                  Primary
                                </span>
                              ) : k.enabled ? (
                                <span className="rounded border border-line bg-card px-1.5 py-0.5 font-mono text-[10px] uppercase text-muted">
                                  Fallback #{idx}
                                </span>
                              ) : (
                                <span className="rounded bg-danger/15 px-1.5 py-0.5 font-mono text-[10px] uppercase text-danger">
                                  Disabled
                                </span>
                              )}
                            </div>

                            <div className="mt-0.5 flex flex-wrap items-center gap-2 font-mono text-[10.5px] text-muted">
                              <span>Last used: {when(k.last_used_at)}</span>
                              {k.base_url ? <span>· {k.base_url}</span> : null}
                            </div>
                          </div>
                        </div>

                        <div className="flex items-center gap-2">
                          {/* Live Probe Status Pill */}
                          {isProbing ? (
                            <span className="font-mono text-[11px] text-accent">
                              Probing…
                            </span>
                          ) : probe ? (
                            <span
                              className={cn(
                                "inline-flex items-center gap-1 rounded-md border px-2 py-0.5 font-mono text-[11px]",
                                probe.ok
                                  ? "border-ok/40 bg-ok/10 text-ok"
                                  : "border-danger/40 bg-danger/10 text-danger",
                              )}
                              title={probe.error ?? probe.detail ?? undefined}
                            >
                              {probe.ok ? (
                                <CheckCircle2 className="h-3 w-3" />
                              ) : (
                                <XCircle className="h-3 w-3" />
                              )}
                              {probe.ok
                                ? `${probe.latency_ms} ms · ${probe.detail ?? "OK"}`
                                : (probe.error ?? "Failed")}
                            </span>
                          ) : k.last_error ? (
                            <span
                              className="max-w-[220px] truncate rounded-md border border-danger/30 bg-danger/10 px-2 py-0.5 font-mono text-[10.5px] text-danger"
                              title={k.last_error}
                            >
                              {k.last_error}
                            </span>
                          ) : null}

                          <button
                            type="button"
                            onClick={() => void onProbeKey(k.id)}
                            disabled={isProbing}
                            className="flex items-center gap-1 rounded-md border border-line bg-card px-2.5 py-1 text-[11.5px] font-medium text-accent hover:border-accent/50 disabled:opacity-40"
                            title="Test this API key now"
                          >
                            <Zap className="h-3 w-3" />
                            Test
                          </button>
                          <button
                            type="button"
                            onClick={() => void onToggle(k)}
                            className="rounded-md border border-line bg-card px-2.5 py-1 text-[11.5px] text-muted hover:text-fg"
                          >
                            {k.enabled ? "Disable" : "Enable"}
                          </button>
                          <button
                            type="button"
                            onClick={() => void onDelete(k.id)}
                            className="rounded-md p-1.5 text-muted hover:bg-line hover:text-danger"
                            title="Delete key"
                          >
                            <Trash2 className="h-3.5 w-3.5" />
                          </button>
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
