// A listener that captured the `EventTarget` it was registered on, made and
// dropped every turn.
//
//   ./target/release/tsllvm build --stats examples/leaks/event_target.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. This is the cycle
// the standard gives no way out of: the four builtin emitters release their
// lists when the socket closes, and an `EventTarget` has no such moment, so
// what breaks the loop is the collector walking a registration to the closure
// on it and the environment behind that.

const TURNS = Number(process.argv[2] ?? "500");

class Counter {
  target: EventTarget = new EventTarget();
  n = 0;
}

// Assigned out of the loop so the object escapes: one that does not is kept in
// the frame, never counted, and measures nothing.
let last: Counter | null = null;
let total = 0;
for (let i = 0; i < TURNS; i++) {
  const c = new Counter();
  c.target.addEventListener("tick", () => { c.n += 1; });
  c.target.dispatchEvent(new Event("tick"));
  total += c.n;
  last = c;
}
console.log(total, last === null ? 0 : last.n);

// The same with a registration that is removed and one that is not, so the
// walk meets a list with an entry taken off it, and with an event carrying a
// payload the walk cannot follow: the `unknown` in a `CustomEvent` goes back
// with the event rather than being taken as part of the group.
let kept: EventTarget | null = null;
let carried = 0;
for (let i = 0; i < TURNS; i++) {
  const t = new EventTarget();
  const gone = (): void => { carried += 1000; };
  t.addEventListener("x", gone);
  t.addEventListener("x", (ev) => {
    if (ev instanceof CustomEvent && typeof ev.detail === "number") carried += ev.detail;
  });
  t.removeEventListener("x", gone);
  t.dispatchEvent(new CustomEvent("x", { detail: 1 }));
  kept = t;
}
console.log(carried, kept === null ? 0 : 1);

// A pair of targets whose listeners each hold the other, so the group is
// larger than the self-loop and the walk has somewhere to go before it comes
// back round.
let held: EventTarget | null = null;
let hits = 0;
for (let i = 0; i < TURNS; i++) {
  const a = new EventTarget();
  const b = new EventTarget();
  a.addEventListener("ping", () => { b.dispatchEvent(new Event("pong")); });
  b.addEventListener("pong", () => { hits += 1; });
  a.dispatchEvent(new Event("ping"));
  held = a;
}
console.log(hits, held === null ? 0 : 1);
