import { parseUnitsToWei } from "./units.ts";

export function validFixedAmount(amount: string, decimals: number): boolean {
  const raw = parseUnitsToWei(amount, decimals);
  return raw !== null && raw !== "0";
}

export function reserveWei(nativeMax: boolean, input: string): bigint | null {
  if (!nativeMax) return 0n;
  const raw = parseUnitsToWei(input.trim() || "0.0003", 18);
  return raw === null ? null : BigInt(raw);
}

// Only the current request owns the quote, error and spinner.
export async function requestQuote<T>(
  revision: { current: number },
  fetchQuote: () => Promise<T>,
  setQuote: (result: T | null) => void,
  setError: (error: string | null) => void,
  setQuoting: (busy: boolean) => void,
) {
  const mine = ++revision.current;
  setQuoting(true);
  setError(null);
  try {
    const result = await fetchQuote();
    if (revision.current === mine) setQuote(result);
  } catch (e) {
    if (revision.current !== mine) return;
    setQuote(null);
    setError(String(e));
  } finally {
    if (revision.current === mine) setQuoting(false);
  }
}
