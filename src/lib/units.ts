export function formatUnits(wei: string, decimals: number): string {
  try {
    const neg = wei.startsWith("-");
    const raw = neg ? wei.slice(1) : wei;
    if (!/^(?:[0-9]+|0[xX][0-9a-fA-F]+)$/.test(raw)) return wei;
    const digits = BigInt(raw).toString();
    if (decimals === 0) return (neg ? "-" : "") + digits;
    const padded = digits.padStart(decimals + 1, "0");
    const whole = padded.slice(0, padded.length - decimals);
    const frac = padded.slice(padded.length - decimals).replace(/0+$/, "");
    const body = frac ? `${whole}.${frac}` : whole;
    return (neg ? "-" : "") + body;
  } catch {
    return wei;
  }
}

export function parseUnitsToWei(input: string, decimals: number): string | null {
  const t = input.trim();
  if (!t || !/^\d+(\.\d+)?$/.test(t)) return null;
  const [whole, fracRaw = ""] = t.split(".");
  if (fracRaw.length > decimals) return null;
  const frac = fracRaw.padEnd(decimals, "0");
  const combined = `${whole}${frac}`.replace(/^0+(?=\d)/, "");
  return combined || "0";
}
