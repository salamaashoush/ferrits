// A listener that captured the object it was registered on, made and dropped
// every turn.
//
//   ./target/release/tsllvm build --stats examples/leaks/closure_cycles.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. What this
// measures is the one link counting cannot break and the walk used to stop at:
// the array holds the closure, the closure holds the environment it captured,
// and the environment holds the object the array belongs to. Every step of
// that is a reference and none of them ever reaches zero.
//
// It was 192 bytes a turn before the traversal went through a closure, which
// is the whole group: the object, its array and payload, the closure and the
// environment behind it.

const TURNS = Number(process.argv[2] ?? "500");

class Target {
  listeners: (() => void)[] = [];
  n = 0;
}

// The plain shape: one object, one listener, one capture of the object.
let last: Target | null = null;
let total = 0;
for (let i = 0; i < TURNS; i++) {
  const t = new Target();
  t.listeners.push(() => { t.n += 1; });
  for (const f of t.listeners) f();
  total += t.n;
  // Assigned out of the loop so the object escapes: one that does not is kept
  // in the frame and never counted at all, which measures nothing.
  last = t;
}
console.log(total, last === null ? 0 : last.n);

// A pair of objects reached through each other's listeners, which is the same
// cycle with a step in the middle that is not the object the closure names.
class Pair {
  peer: Pair | null = null;
  on: (() => number)[] = [];
  hits = 0;
}
let kept: Pair | null = null;
let hits = 0;
for (let i = 0; i < TURNS; i++) {
  const a = new Pair();
  const b = new Pair();
  a.peer = b;
  b.peer = a;
  a.on.push(() => { b.hits += 1; return b.hits; });
  b.on.push(() => { a.hits += 1; return a.hits; });
  for (const f of a.on) hits += f();
  for (const f of b.on) hits += f();
  kept = a;
}
console.log(hits, kept === null ? 0 : kept.hits);

// A closure held in a field rather than in an array, so the walk reaches it
// through a slot the compiler laid out rather than through a payload.
class Slot {
  run: () => number = () => 0;
  seen = 0;
}
let held: Slot | null = null;
let seen = 0;
for (let i = 0; i < TURNS; i++) {
  const s = new Slot();
  s.run = () => { s.seen += 2; return s.seen; };
  seen += s.run();
  held = s;
}
console.log(seen, held === null ? 0 : held.seen);
