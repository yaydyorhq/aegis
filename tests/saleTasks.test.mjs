import test from "node:test";
import assert from "node:assert/strict";
import { latestApproval, transferQuantity } from "../src/lib/saleTasks.ts";
import { requestQuote as requestPlan } from "../src/lib/swapQuote.ts";

test("ERC-1155 transfer quantities are whole and bounded by inventory", () => {
  for (const [raw, expected] of [["1.99", 1], ["2.8", 2], ["-1", 1], ["", 1], ["999", 5]]) {
    assert.equal(transferQuantity(raw, 5), expected);
  }
});

test("new approval failure supersedes old confirmation for the exact operator", () => {
  const approval = { wallet_id: 1, chain_id: 1, to: "0xAb", data: "0xCd" };
  const old = { id: 1, wallet_id: 1, chain_id: 1, contract: "0xab", calldata: "0xcd", status: "confirmed" };
  const failed = { ...old, id: 2, status: "failed", error: "reverted" };
  const unrelated = [
    { ...old, id: 3, wallet_id: 2 },
    { ...old, id: 4, chain_id: 10 },
    { ...old, id: 5, calldata: "0xff" },
    { ...old, id: 6, contract: "0xff" },
  ];
  assert.equal(latestApproval(unrelated, approval), undefined);
  assert.equal(latestApproval([failed, old, ...unrelated], approval), failed);
});

test("editing a sale form invalidates an outstanding preview without another request", async () => {
  const revision = { current: 0 };
  const pending = Promise.withResolvers();
  const changes = [];
  const record = (value) => changes.push(value);
  const plan = requestPlan(revision, () => pending.promise, record, record, record);
  revision.current++;
  changes.length = 0;
  pending.resolve({ sales: ["obsolete"] });
  await plan;
  assert.deepEqual(changes, []);
});
