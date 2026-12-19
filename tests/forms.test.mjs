import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";
import ts from "typescript";
import { create } from "zustand";

function page(name) {
  const path = "src/" + name + ".tsx";
  return ts.createSourceFile(path, readFileSync(path, "utf8"), ts.ScriptTarget.Latest);
}

// Run the actual handlers in isolation with stubbed state setters and IPC.
function handler(source, name, scope) {
  let code;
  function visit(node) {
    if (ts.isFunctionDeclaration(node) && node.name?.text === name) code = node.getText(source);
    if (ts.isVariableDeclaration(node) && node.name.getText(source) === name)
      code = "const " + node.getText(source) + ";";
    ts.forEachChild(node, visit);
  }
  visit(source);
  assert.ok(code, name);
  return runInNewContext(ts.transpile(code, {target: ts.ScriptTarget.ES2022}) + "\n" + name, scope);
}

test("OpenSea form submits through the stage handler even on Enter", async () => {
  const mint = page("pages/Minting");
  let stages = 0;
  const submit = handler(mint, "onEnqueue", {
    tab: "opensea", fetchingOpenSea: false,
    onEnqueueOpenSeaStage: () => stages++,
  });
  await submit({preventDefault() {}});
  assert.equal(stages, 1);
  assert.match(mint.text, /onSubmit=\{onEnqueue\}/);
  assert.match(mint.text, /type="datetime-local"\s+step="1"/);
  assert.match(mint.text, /<div>Mode<\/div>\s*<div>Sched<\/div>/);
  assert.ok(mint.text.indexOf("<ModeBadge ") < mint.text.indexOf("title={t.scheduled_at"));
});

test("eligibility queue uses checked matrix even after editing form inputs", async () => {
  const enqueue = handler(page("pages/EligibleCheck"), "enqueueBatch", {
    chainId: "10", collection: "edited",
    matrix: {chain_id: 8453, collection: "checked"},
    ipc: (cmd, payload) => ({cmd, ...payload}),
  });
  const {cmd, args} = await enqueue([7]);
  assert.equal(cmd, "mint_opensea_enqueue");
  assert.equal(args.collection, "checked");
  assert.equal(args.chain_id, 8453);
});

test("wallet errors close the confirmation modal and remain visible", async () => {
  const wallets = page("pages/Wallets");
  for (const action of ["onDeleteWallet", "onExportWithPass", "onDeleteGroup"]) {
    const state = {pending: true};
    await handler(wallets, action, {
      ipc: async () => { throw "wrong passphrase"; },
      setPending: v => state.pending = v,
      setPendingBusy: v => state.busy = v,
      setErr: v => state.error = v,
    })(7, "wrong");
    assert.deepEqual(state, {busy:false, pending:null, error:"wrong passphrase"});
  }
});

test("resumed transfers use the job's explorer and settings identify the installed database", () => {
  const chains = [1, 10].map(chain_id => ({chain_id, explorer:"https://example.invalid/" + chain_id + "/"}));
  const result = handler(page("features/funds/ManageFundsModal"), "explorer", {
    chains, job: {chain_id: 10}, chainId: 1, useMemo: f => f(),
  });
  assert.equal(result, "https://example.invalid/10");
  const config = JSON.parse(readFileSync("src-tauri/tauri.conf.json", "utf8"));
  assert.ok(page("pages/Settings").text.includes("AppData\\Roaming\\" + config.identifier + "\\aegis.db"));
});

test("missing custom origin blocks saving a key before IPC", async () => {
  let error;
  const api = page("pages/ApiSettings");
  await handler(api, "onSave", {key: "fake", selectedProvider: "custom", baseUrl: "  ",
    setErr: v => error = v})( {preventDefault() {}} );
  assert.match(error, /Base URL/);
  assert.match(api.text, /required=\{selectedProvider === "custom"\}/);
});

test("auto-lock skips meta_get when locked and resets activity on unlock", async () => {
  const shell = page("components/layout/AppShell");
  let effectCode;
  function visit(node) {
    if (
      ts.isCallExpression(node) &&
      ts.isIdentifier(node.expression) &&
      node.expression.text === "useEffect" &&
      node.arguments[0]?.getText(shell).includes("vault_autolock")
    ) {
      effectCode = node.arguments[0].getText(shell);
    }
    ts.forEachChild(node, visit);
  }
  visit(shell);
  assert.ok(effectCode, "auto-lock useEffect");
  const effectJs = ts.transpile("const effect = " + effectCode + ";", {target: ts.ScriptTarget.ES2022}) + "\neffect";

  const makeHarness = ({unlocked, initialLastActivity, now, ipcImpl}) => {
    const intervals = [];
    const listeners = new Map();
    let lockCalls = 0;
    let autoLocked = false;
    const vaultState = {
      status: {unlocked},
      lock: async () => { lockCalls++; vaultState.status = {unlocked: false}; },
    };
    const lastActivity = {current: initialLastActivity};
    let currentNow = now;
    const runEffect = runInNewContext(effectJs, {
      unlocked,
      lastActivity,
      Date: {now: () => currentNow},
      ipc: ipcImpl,
      useVaultStore: {getState: () => vaultState},
      setAutoLocked: v => { autoLocked = v; },
      window: {
        addEventListener: (e, fn) => listeners.set(e, fn),
        removeEventListener: e => listeners.delete(e),
        setInterval: fn => { intervals.push(fn); return intervals.length; },
        clearInterval: () => { intervals.length = 0; },
      },
    });
    const cleanup = runEffect();
    return {
      intervals, listeners, lastActivity, vaultState, cleanup,
      setNow: v => { currentNow = v; },
      get lockCalls() { return lockCalls; },
      get autoLocked() { return autoLocked; },
    };
  };

  // Locked: effect must not register listeners, start an interval, or query meta_get.
  let metaCalls = 0;
  const locked = makeHarness({
    unlocked: false, initialLastActivity: 0, now: 600_000,
    ipcImpl: async () => { metaCalls++; return "1"; },
  });
  assert.equal(locked.listeners.size, 0);
  assert.equal(locked.intervals.length, 0);
  assert.equal(metaCalls, 0);

  // Unlock after long idle: lastActivity resets to now so first tick must not lock.
  const h = makeHarness({
    unlocked: true, initialLastActivity: 0, now: 600_000,
    ipcImpl: async (cmd, args) => {
      assert.equal(cmd, "meta_get");
      assert.equal(args.key, "vault_autolock");
      metaCalls++;
      return "1";
    },
  });
  assert.equal(h.lastActivity.current, 600_000);
  h.intervals[0]();
  await new Promise(r => setImmediate(r));
  assert.equal(metaCalls, 1);
  assert.equal(h.lockCalls, 0);

  // If store flips to locked before cleanup runs, tick skips meta_get entirely.
  h.vaultState.status = {unlocked: false};
  h.intervals[0]();
  await new Promise(r => setImmediate(r));
  assert.equal(metaCalls, 1);

  // Unlocked and genuinely idle past 1 min: locks and sets autoLocked=true.
  h.vaultState.status = {unlocked: true};
  h.setNow(660_000);
  h.intervals[0]();
  await new Promise(r => setImmediate(r));
  assert.equal(h.lockCalls, 1);
  assert.equal(h.autoLocked, true);

  // Cleanup cancels an in-flight meta_get before it can lock.
  const pendingMeta = Promise.withResolvers();
  const racing = makeHarness({
    unlocked: true, initialLastActivity: 0, now: 600_000,
    ipcImpl: () => pendingMeta.promise,
  });
  racing.setNow(660_000);
  racing.intervals[0]();
  racing.cleanup();
  pendingMeta.resolve("1");
  await new Promise(r => setImmediate(r));
  assert.equal(racing.lockCalls, 0);
  assert.equal(racing.autoLocked, false);
});

test("wallet store clears on lock and drops stale in-flight results", async () => {
  const src = readFileSync("src/store/app.ts", "utf8");
  const {outputText} = ts.transpileModule(src, {
    compilerOptions: {module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022},
  });
  let ipcImpl = async () => null;
  const exports = {};
  const module = {exports};
  runInNewContext(outputText, {
    exports,
    module,
    require: id => {
      if (id === "zustand") return {create};
      if (id === "../lib/ipc") return {ipc: (cmd, args) => ipcImpl(cmd, args)};
      throw new Error("unexpected import: " + id);
    },
    window: {matchMedia: () => ({matches: false, addEventListener() {}})},
    document: {documentElement: {classList: {toggle() {}}}},
    localStorage: {getItem: () => null, setItem() {}},
  });
  const {useVaultStore, useWalletStore} = module.exports;
  const plain = v => JSON.parse(JSON.stringify(v));

  // Locked: load and refresh must not call wallet_list/group_list.
  const calls = [];
  ipcImpl = async cmd => { calls.push(cmd); return []; };
  useVaultStore.setState({status: {initialized: true, unlocked: false}});
  await useWalletStore.getState().load();
  await useWalletStore.getState().refresh();
  assert.deepEqual(calls, []);

  // Unlocked: load populates wallets and groups; lock clears them immediately.
  const sampleWallets = [{id: 1, label: "w1", address: "0x1", group_id: null}];
  const sampleGroups = [{id: 1, name: "g1"}];
  useVaultStore.setState({status: {initialized: true, unlocked: true}});
  ipcImpl = async cmd => cmd === "wallet_list" ? sampleWallets : cmd === "group_list" ? sampleGroups : null;
  await useWalletStore.getState().load();
  assert.deepEqual(plain(useWalletStore.getState().wallets), sampleWallets);
  assert.deepEqual(plain(useWalletStore.getState().groups), sampleGroups);

  await useVaultStore.getState().lock();
  assert.deepEqual(plain(useWalletStore.getState().wallets), []);
  assert.deepEqual(plain(useWalletStore.getState().groups), []);
  assert.equal(useWalletStore.getState().loading, false);
  assert.equal(useWalletStore.getState().error, null);

  // Stale in-flight load and refresh results (resolve and reject) are dropped even after re-unlock.
  for (const method of ["load", "refresh"]) {
    for (const outcome of ["resolve", "reject"]) {
      useVaultStore.setState({status: {initialized: true, unlocked: true}});
      const pending = Promise.withResolvers();
      ipcImpl = async cmd => {
        if (cmd === "wallet_list" || cmd === "group_list") return pending.promise;
        return null;
      };
      const inflight = useWalletStore.getState()[method]();
      if (method === "load") assert.equal(useWalletStore.getState().loading, true);
      await useVaultStore.getState().lock();
      useVaultStore.setState({status: {initialized: true, unlocked: true}});
      pending[outcome](outcome === "resolve" ? sampleWallets : new Error("stale"));
      await inflight;
      assert.deepEqual(plain(useWalletStore.getState().wallets), []);
      assert.deepEqual(plain(useWalletStore.getState().groups), []);
      assert.equal(useWalletStore.getState().loading, false);
      assert.equal(useWalletStore.getState().error, null);
    }
  }

  // Transition to unlocked=false via vault_status refresh also clears wallets.
  ipcImpl = async cmd => cmd === "wallet_list" ? sampleWallets : cmd === "group_list" ? sampleGroups : {initialized: true, unlocked: false};
  await useWalletStore.getState().load();
  assert.equal(useWalletStore.getState().wallets.length, 1);
  await useVaultStore.getState().refresh();
  assert.deepEqual(plain(useWalletStore.getState().wallets), []);
  assert.deepEqual(plain(useWalletStore.getState().groups), []);

  // Superseded load followed by refresh must not leave loading stuck true.
  useVaultStore.setState({status: {initialized: true, unlocked: true}});
  const slowLoad = Promise.withResolvers();
  const fastRefresh = Promise.withResolvers();
  let phase = "slow";
  ipcImpl = async () => phase === "slow" ? slowLoad.promise : fastRefresh.promise;
  const pLoad = useWalletStore.getState().load();
  assert.equal(useWalletStore.getState().loading, true);
  phase = "fast";
  const pRefresh = useWalletStore.getState().refresh();
  fastRefresh.resolve(sampleWallets);
  await pRefresh;
  assert.equal(useWalletStore.getState().loading, false);
  assert.deepEqual(plain(useWalletStore.getState().wallets), sampleWallets);
  slowLoad.resolve([]);
  await pLoad;
  assert.deepEqual(plain(useWalletStore.getState().wallets), sampleWallets);
});
