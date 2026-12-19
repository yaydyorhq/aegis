import assert from "node:assert/strict";
import test from "node:test";
import { formatUnits, parseUnitsToWei } from "../src/lib/units.ts";

test("hex values are converted before decimal scaling", () => {
  assert.equal(formatUnits("0x10", 0), "16");
  assert.equal(formatUnits("-0Xff", 2), "-2.55");
  assert.equal(formatUnits("0x0f4240", 6), "1");
  assert.equal(formatUnits("0xzz", 6), "0xzz");
});

test("formatting preserves small fractions and integer trailing zeros", () => {
  assert.equal(formatUnits("1", 18), "0.000000000000000001");
  assert.equal(formatUnits("100", 0), "100");
  assert.equal(formatUnits("1200000", 6), "1.2");
});

test("MAX subtracts the reserve without losing a single wei", () => {
  const reserve = BigInt(parseUnitsToWei("0.0003", 18));
  assert.equal(formatUnits(String(1000000000000000001n - reserve), 18), "0.999700000000000001");
});

test("parsing rejects malformed and overprecision input", () => {
  for (const value of ["", "1e6", "-1", "1,000", "1.0000001", "."]) {
    assert.equal(parseUnitsToWei(value, 6), null);
  }
  assert.equal(parseUnitsToWei(" 0001.02 ", 6), "1020000");
  assert.equal(parseUnitsToWei("0", 18), "0");
});

test("token amounts round trip across common precisions and uint256 limits", () => {
  for (const decimals of [0, 6, 8, 18, 24]) {
    for (const raw of [0n, 1n, 100n, 123456789123456789n, 2n ** 256n - 1n]) {
      assert.equal(parseUnitsToWei(formatUnits(String(raw), decimals), decimals), String(raw));
    }
  }
});
