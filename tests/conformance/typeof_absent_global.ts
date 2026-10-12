// tsc-diverges: TS2304 -- `window` is `lib.dom`'s, which the gate's `tsc`
// tsc-diverges: TS2584 -- is not given; so is `document`, under its own code.
//
// A name nothing binds and this runtime has no global of: `typeof` answers
// "undefined" and does not throw, which is what a library asking where it
// runs is counting on.
const hasWindow: boolean = typeof window !== "undefined";
const hasDocument = typeof (document) === "object";

function where(): string {
  if (typeof window === "undefined") {
    return typeof document === "undefined" ? "no page" : "half a page";
  }
  return "page";
}

// The global by its prefix, as a value and as a type, with a stand-in for a
// runtime that has none.
const env: Record<string, string | undefined> = globalThis.process?.env || {};
const shim: Partial<typeof globalThis.process> = globalThis.process || { env };
const platform: string = shim.platform || "";

console.log(hasWindow, hasDocument, where(), typeof window, typeof process, typeof undefined);
console.log(platform.length > 0, typeof env, typeof shim.pid);
