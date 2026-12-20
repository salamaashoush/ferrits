// A cycle that passes through a captured variable something assigns to,
// made and dropped every turn.
//
//   ./target/release/ferrits build --stats tests/leaks/cell_cycles.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. A variable a
// closure captures and something assigns is a cell, an allocation of its own
// between the environment and what it holds. The walk stopped at one, so an
// object whose listener reached it through a reassigned callback was never
// collected: a stream's `finished` keeps its callback that way, and every
// `for await` over a stream left the stream behind.

const TURNS = Number(process.argv[2] ?? "500");

class Target {
  listeners: (() => void)[] = [];
  n = 0;
}

const nop = (): void => {};

// The callback is reassigned, so the listener reaches it through a cell, and
// the callback reaches the object the listener is on.
let total = 0;
let last: Target | null = null;
for (let i = 0; i < TURNS; i++) {
  const t = new Target();
  let callback: () => void = () => { t.n += 1; };
  t.listeners.push(() => callback());
  for (const f of t.listeners) f();
  if (t.n > 1) callback = nop;
  total += t.n;
  last = t;
}
console.log(total, last === null ? 0 : last.n);

// Two cells in a row: a cleanup that clears the callback, both reassigned,
// the shape `finished` itself has.
let cleared = 0;
for (let i = 0; i < TURNS; i++) {
  const t = new Target();
  let callback: () => void = () => { t.n += 2; };
  let cleanup = (): void => { callback = nop; };
  t.listeners.push(() => { callback(); cleanup(); });
  if (i < 0) cleanup = nop;
  for (const f of t.listeners) f();
  for (const f of t.listeners) f();
  cleared += t.n;
  last = t;
}
console.log(cleared, last === null ? 0 : last.n);
