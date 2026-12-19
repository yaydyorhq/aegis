import { create } from "zustand";
import { ipc } from "../lib/ipc";
import type { MintTaskRow } from "../lib/types";
import { useVaultStore } from "./app";
import { notifyOs, playChime, stopChime } from "../lib/notify";
import { pushToast } from "../components/ui";
import { shortAddress } from "../lib/utils";

/**
 * App-wide mint task feed. One 4s poll (started from AppShell) keeps the task
 * list warm and fires status-change toasts no matter which page the user is
 * on — the previous per-page poll went silent the moment a mint confirmed
 * while the user was looking at the Dashboard.
 */

interface MintTaskFeed {
  tasks: MintTaskRow[];
  refresh: () => Promise<void>;
}

const seenIds = new Set<number>();
const seenStatuses = new Map<number, string>();
let primed = false;
let suppressNewToast = false;
let session = 0;
let latestRequest = 0;
let timer: number | null = null;

function active(epoch: number): boolean {
  return timer != null && epoch === session && !!useVaultStore.getState().status?.unlocked;
}

function applyNotifications(next: MintTaskRow[], epoch: number): void {
  const statusHits: { title: string; detail: string; tone: "ok" | "error" }[] =
    [];
  const newIds: number[] = [];
  for (const t of next) {
    if (!primed) {
      // First load after app start — seed history without toasting it.
      seenIds.add(t.id);
      seenStatuses.set(t.id, t.status);
      continue;
    }
    if (!seenIds.has(t.id)) {
      seenIds.add(t.id);
      seenStatuses.set(t.id, t.status);
      if (!suppressNewToast) newIds.push(t.id);
    } else {
      const prev = seenStatuses.get(t.id);
      if (prev && prev !== t.status) {
        seenStatuses.set(t.id, t.status);
        if (t.status === "confirmed" || t.status === "simulated") {
          statusHits.push({
            title: `Mint #${t.id} ${t.status}`,
            detail: t.tx_hash
              ? shortAddress(t.tx_hash, 8)
              : shortAddress(t.contract, 6),
            tone: "ok",
          });
        } else if (
          t.status === "unconfirmed" ||
          t.status === "failed" ||
          t.status === "canceled" ||
          t.status === "cancelled"
        ) {
          statusHits.push({
            title: `Mint #${t.id} ${t.status}`,
            detail: (t.error || t.status).slice(0, 140),
            tone: "error",
          });
        }
      }
    }
  }
  primed = true;
  suppressNewToast = false;
  if (newIds.length > 0) {
    const list = newIds.map((id) => `#${id}`).join(", ");
    const row = next.find((t) => t.id === newIds[0]);
    pushToast(
      newIds.length === 1
        ? `New mint task ${list}`
        : `New mint tasks ${list}`,
      "info",
      row ? shortAddress(row.contract, 6) : undefined,
    );
  }
  for (const hit of statusHits) {
    pushToast(hit.title, hit.tone, hit.detail);
    // Mint results deserve to reach you even when the window is minimized —
    // an OS notification while hidden (the toast already covers the visible
    // case), and a chime either way. Both behind the Settings toggles.
    if (!active(epoch)) return;
    if (document.hidden) void notifyOs(hit.title, hit.detail, () => active(epoch));
    playChime(hit.tone === "ok");
  }
}

export const useMintTaskFeed = create<MintTaskFeed>((set) => ({
  tasks: [],
  refresh: async () => {
    const epoch = session;
    if (!active(epoch)) return;
    const request = ++latestRequest;
    try {
      const t = await ipc<MintTaskRow[]>("mint_list");
      if (!active(epoch) || request !== latestRequest) return;
      applyNotifications(t, epoch);
      set({ tasks: t });
    } catch {
      /* keep the last known list on transient errors */
    }
  },
}));

/** The page that just enqueued already toasted — skip the duplicate. */
export function suppressNextNewTaskToast(): void {
  if (active(session)) suppressNewToast = true;
}

/** Invalidate pending IPC and permission prompts synchronously on lock. */
export function startMintTaskFeed() {
  if (timer != null || !useVaultStore.getState().status?.unlocked) return;
  const epoch = ++session;
  const stop = () => {
    if (epoch !== session) return;
    session++;
    unsubscribe();
    if (timer != null) window.clearInterval(timer);
    timer = null;
    seenIds.clear();
    seenStatuses.clear();
    primed = false;
    suppressNewToast = false;
    useMintTaskFeed.setState({ tasks: [] });
    stopChime();
  };
  const unsubscribe = useVaultStore.subscribe((state) => {
    if (!state.status?.unlocked) stop();
  });
  const refresh = () => void useMintTaskFeed.getState().refresh();
  timer = window.setInterval(refresh, 4000);
  refresh();
  return stop;
}
