import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import ts from "typescript";

function sources(root) {
  return readdirSync(root, {recursive: true, withFileTypes: true})
    .filter(file => file.isFile())
    .map(file => file.parentPath + "/" + file.name);
}

test("source files decode as UTF-8 and contain no mojibake markers", () => {
  const decoder = new TextDecoder("utf-8", {fatal: true});
  const files = [...sources("src"), ...sources("src-tauri/src")];
  for (const file of files) {
    const content = decoder.decode(readFileSync(file));
    const suspect = content.match(/[\ufffd\u0080-\u009f]|(?:\u00c2|\u00c3|\u00e2|\u00f0|\u00ef)[\u0080-\u00bf\u2010-\u203f\u20ac\u2122\u0152\u0153\u0178\u0160\u0161\u017d\u017e\u0192]/u);
    assert.ok(!suspect, file + " at offset " + suspect?.index);
  }
  console.log(files.length + " UTF-8 source files checked");
});

test("every frontend IPC call resolves to a registered Tauri command", () => {
  const rust = readFileSync("src-tauri/src/lib.rs", "utf8");
  const body = rust.split("tauri::generate_handler![")[1].split("]")[0].replace(/\/\/[^\n]*/g, "");
  const commands = new Set([...body.matchAll(/commands::\w+::(\w+)/g)].map(m => m[1]));
  const used = new Set();
  let calls = 0;
  for (const file of sources("src").filter(file => /\.tsx?$/.test(file))) {
    const source = ts.createSourceFile(file, readFileSync(file, "utf8"), ts.ScriptTarget.Latest);
    function check(arg) {
      if (ts.isConditionalExpression(arg)) {
        check(arg.whenTrue);
        check(arg.whenFalse);
        return;
      }
      const label = file + " " + arg.getText(source);
      assert.ok(ts.isStringLiteralLike(arg), "unresolved command " + label);
      assert.ok(commands.has(arg.text), "unregistered command " + label);
      used.add(arg.text);
    }
    function visit(node) {
      if (ts.isCallExpression(node) && ts.isIdentifier(node.expression) && node.expression.text === "ipc") {
        calls++;
        check(node.arguments[0]);
      }
      ts.forEachChild(node, visit);
    }
    visit(source);
  }
  assert.ok(used.has("collection_pnl_rescan"));
  console.log(calls + " IPC calls, " + used.size + " commands used, " + commands.size + " registered");
});
