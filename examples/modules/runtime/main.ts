// bun-diverges: bun is bun and picks its own branch, which is the point.
//
// One implementation per runtime, chosen by the checks `unjs/std-env` uses.
// Every one of them is a constant here, because the target is known when the
// program is compiled, so the arms that cannot run are not merely dead code:
// the loader never collects their specifiers, so their files are never read,
// never parsed and never compiled.
//
// `impl.bun.ts` imports `bun:sqlite`, which this compiler does not have. That
// costs nothing on a target that is not bun, which is the whole point: a
// cross-runtime library does not have to be split into packages to be used.
declare const Bun: unknown;
declare const window: unknown;
declare const document: unknown;

// `await` at the top level needs this file to be a module, which it otherwise
// would not be: every import in it is inside a branch.
export {};

let label: () => string;
if (typeof Bun !== "undefined") {
  label = (await import("./impl.bun.ts")).label;
} else if ("Deno" in globalThis) {
  label = (await import("./impl.deno.ts")).label;
} else if (typeof window !== "undefined" || typeof document !== "undefined") {
  label = (await import("./impl.browser.ts")).label;
} else {
  label = (await import("./impl.node.ts")).label;
}
console.log(label());
