import type { MintTaskRow, PlannedApproval } from "./types";

export function transferQuantity(raw: string, owned: number) {
  return Math.max(1, Math.floor(Math.min(owned, Number(raw) || 1, Number.MAX_SAFE_INTEGER)));
}

export function latestApproval(tasks: MintTaskRow[], approval: PlannedApproval) {
  let latest: MintTaskRow | undefined;
  for (const task of tasks) {
    if (
      task.wallet_id === approval.wallet_id &&
      task.chain_id === approval.chain_id &&
      task.contract.toLowerCase() === approval.to.toLowerCase() &&
      task.calldata?.toLowerCase() === approval.data.toLowerCase() &&
      (!latest || task.id > latest.id)
    ) latest = task;
  }
  return latest;
}
