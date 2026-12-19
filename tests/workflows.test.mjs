import assert from "node:assert/strict";
import test from "node:test";
import { requestQuote, reserveWei, validFixedAmount } from "../src/lib/swapQuote.ts";
import { shouldPollFunds } from "../src/lib/fundPolling.ts";

test("fixed swap rejects non-decimal, zero and overprecision amounts", () => {
  for (const amount of ["Infinity", "NaN", "1e-5", "0.0000001", "0.0", "-2", "0x12"]) {
    assert.equal(validFixedAmount(amount, 6), false, amount);
  }
  assert.equal(validFixedAmount("0.000001", 6), true);
  assert.equal(validFixedAmount("1.1", 0), false);
});

test("only native MAX consumes the gas reserve", () => {
  assert.equal(reserveWei(false, "Infinity"), 0n);
  assert.equal(reserveWei(false, "100"), 0n);
  assert.equal(reserveWei(true, "Infinity"), null);
  assert.equal(reserveWei(true, ""), 300000000000000n);
  assert.equal(reserveWei(true, "0.000000000000000001"), 1n);
});

for (const outcome of ["resolve", "reject"]) {
  test(`stale quote ${outcome} cannot clear a newer spinner or update results`, async () => {
    const revision = { current: 0 };
    const changes = [];
    const request = (pending) => requestQuote(
      revision, () => pending.promise,
      (quote) => changes.push(["quote", quote]),
      (error) => changes.push(["error", error]),
      (busy) => changes.push(["busy", busy]),
    );
    const first = Promise.withResolvers();
    const second = Promise.withResolvers();
    const old = request(first);
    const current = request(second);
    changes.length = 0;
    first[outcome]("stale");
    await old;
    assert.deepEqual(changes, []);
    second.resolve("current");
    await current;
    assert.deepEqual(changes, [["quote", "current"], ["busy", false]]);
  });
}

test("stopped fund jobs poll only until all in-flight rows settle", () => {
  assert.equal(shouldPollFunds("running", []), true);
  assert.equal(shouldPollFunds("stopped", []), false);
  const settled = ["confirmed", "failed", "skipped", "pending"].map(status => ({ status }));
  assert.equal(shouldPollFunds("stopped", settled), false);
  for (const status of ["signing", "broadcasting", "confirming"]) {
    assert.equal(shouldPollFunds("stopped", [...settled, { status }]), true);
  }
  assert.equal(shouldPollFunds("done", [{ status: "confirming" }]), false);
});
