export function shouldPollFunds(
  status: string,
  rows: readonly { status: string }[],
): boolean {
  return status === "running" || (status === "stopped" && rows.some(
    (row) => ["signing", "broadcasting", "confirming"].includes(row.status),
  ));
}
