import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import ts from "typescript";

// Run the page-local helpers without starting React or loading the Tauri runtime.
function helpers(page, names) {
  const file = `src/pages/${page}.tsx`;
  const src = ts.createSourceFile(file, readFileSync(file, "utf8"), ts.ScriptTarget.Latest);
  const code = src.statements
    .filter(node => ts.isFunctionDeclaration(node) && names.includes(node.name.text))
    .map(node => node.getText(src)).join("\n");
  const js = ts.transpile(code, {target: ts.ScriptTarget.ES2022});
  return runInNewContext(`${js}\n({${names.join(",")}})`, {document: {hidden: false}});
}

const pnl = helpers("Pnl", ["toggleWallet", "nativeUnit", "nativeQuote", "recordsForUnit", "floorLabel"]);
const board = helpers("Dashboard", ["gasLabel", "createPoll", "sparkValues"]);

test("wallet toggles produce independent selections, starting with all visible wallets", () => {
  const first = pnl.toggleWallet(null, [2, 4], 2, false);
  const second = pnl.toggleWallet(first, [2, 4], 2, true);
  assert.deepEqual([...first], [4]);
  assert.deepEqual([...second], [4, 2]);
  assert.match(pnl.floorLabel("seaport-sales", 250), /Seaport.*2\.5%/);
});

test("mixed native balances stay separate in analytics, cards and sparklines", () => {
  const rows = ["BNB", "APE", "POL", "ETH", "eth"].map(native_symbol => ({result: {native_symbol}}));
  assert.equal(pnl.recordsForUnit(rows, "ETH").length, 2);
  assert.equal(pnl.recordsForUnit(rows, "BNB").length, 1);
  for (const symbol of ["BNB", "APE", "POL", ""]) assert.equal(pnl.nativeQuote(symbol, 123), null);
  assert.equal(pnl.nativeQuote("ETH", 123), 123);
  const history = rows.map(({result}, i) => ({...result, net_eth: String(i)}));
  assert.deepEqual([...board.sparkValues(history, "APE")], [1]);
  assert.deepEqual([...board.sparkValues(history, undefined)], []);
  assert.equal(board.gasLabel(0.05), "0.0500 gwei");
});

test("dashboard poll skips overlapping requests and ignores late replies after cleanup", async () => {
  const deferred = Promise.withResolvers();
  let requests = 0;
  let updates = 0;
  const poll = board.createPoll(async current => {
    requests++;
    await deferred.promise;
    if (current()) updates++;
  });
  const first = poll.tick();
  await poll.tick();
  poll.stop();
  deferred.resolve();
  await first;
  await poll.tick();
  assert.equal(requests, 1);
  assert.equal(updates, 0);
});

test("scan history requests older collections alongside recent scans", () => {
  const page = readFileSync("src/pages/Pnl.tsx", "utf8");
  assert.match(page, /"collection_pnl_records",\s*\{[^}]*includeLatest:\s*true/);
});
