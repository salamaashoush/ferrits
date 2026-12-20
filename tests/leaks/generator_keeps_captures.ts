// A generator over a closure, made every turn and stepped to the end, part
// way, or not at all.
//
//   ./target/release/ferrits build --stats tests/leaks/generator_keeps_captures.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. The frame keeps
// the closure's environment from the call that made the generator until the
// frame is let go, whichever of the three ways that happens.
const TURNS = Number(process.argv[2] ?? "500");

function make(n: number): Generator<string> {
  const word = "w".repeat(1 + (n % 5));
  const parts = [word, word + "!"];
  function* g(): Generator<string> {
    yield parts[0]!;
    yield parts[1]!;
  }
  return g();
}

let total = 0;
for (let i = 0; i < TURNS; i++) {
  if (i % 3 === 0) {
    for (const s of make(i)) total += s.length;
  } else if (i % 3 === 1) {
    const g = make(i);
    total += g.next().value?.length ?? 0;
  } else {
    make(i);
  }
}
console.log(total > 0);
