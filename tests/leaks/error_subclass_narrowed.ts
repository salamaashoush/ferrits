// What a caught subclass of `Error` still holds once `instanceof Error` has
// narrowed it.
//
//   ./target/release/ferrits --stats tests/leaks/error_subclass_narrowed.ts -o /tmp/t
//   /tmp/t 500 ; /tmp/t 1000
//
// `live=` has to be the same at both sizes.
//
// `Error` holds a `cause`, so the collector watches it, and a watched class is
// released by a function of its own. The value in the handler is a `Mine` typed
// as an `Error`: released as the base it was typed as, its own `payload` stayed
// behind, which no count going wrong would show.

class Mine extends Error { payload: string[]; constructor(m: string) { super(m); this.payload = [m, m + "x"]; } }
const turns = Number(process.argv[2] ?? "100");
let acc = 0;
for (let i = 0; i < turns; i++) {
  try { throw new Mine("m" + i); } catch (e) { acc += e instanceof Error ? e.name.length : 0; }
}
console.log(acc);
