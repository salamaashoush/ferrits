// A conditional whose second arm cannot be built at the first arm's type, a
// spread of a narrower interface: each arm is typed as what it is and the two
// join.
interface Registry { view(n: string): string; pick?: (n: string) => string }
interface Pool extends Registry { pick: (n: string) => string; close(): void }
function make(): Registry { return { view: (n) => "v:" + n }; }
function pool(loaded: boolean): Registry & { close(): void } {
  const p = loaded
    ? ({ view: (n: string) => "pv:" + n, pick: (n: string) => "pk:" + n, close() {} } as Pool)
    : { ...make(), close() {} };
  return p;
}
for (const l of [true, false]) { const p = pool(l); console.log(p.view("a"), p.pick?.("b") ?? "none"); p.close(); }
