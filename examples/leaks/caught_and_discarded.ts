// An exception caught by a handler that does not name it.
//
//   ./target/release/tsllvm build --stats examples/leaks/caught_and_discarded.ts -o /tmp/t
//   /tmp/t 2000 && /tmp/t 4000
//
// `live=` on the last line has to be the same at both sizes. `catch (e)` gives
// the reference `ts_throw` handed over to a local, and the release pass drops
// it when that local dies; `catch { }` binds nothing, so for as long as there
// was no handler for that case every caught exception leaked the value it
// carried.
//
// It is worth its own case because of how it hid. Every other leak example
// here writes `catch (e)` and reads the message, so the whole set passed while
// the bare form leaked 128 bytes a throw. `--rc-check` cannot see it either:
// no count ever goes wrong, there is simply one that never comes back down,
// and that is exactly the shape `live=` at two sizes is for.
//
// Four shapes, because the exception slot is one global and each of these
// leaves it differently.
// A subclass is larger than an `Error` and is released through the operations
// the throw site named, not through a size this file could assume.
class Custom extends Error {}

function boom(i: number): number {
  if (i >= 0) {
    throw new Error("boom " + i);
  }
  return 0;
}

const TURNS = Number(process.argv[2] ?? "2000");
let n = 0;

for (let i = 0; i < TURNS; i++) {
  // The bare handler itself.
  try {
    n += boom(i);
  } catch {
    n += 1;
  }

  // A bare handler that throws again while the slot it just discarded is the
  // one the outer handler is about to fill.
  try {
    try {
      n += boom(i);
    } catch {
      throw new Error("again " + i);
    }
  } catch (e) {
    n += (e as Error).message.length;
  }

  // A bare handler with a `finally`, which runs its cleanups between the
  // discard and the join.
  try {
    n += boom(i);
  } catch {
    n += 1;
  } finally {
    n += 1;
  }

  // A subclass, released through the operations the throw site named.
  try {
    throw new Custom("custom " + i);
  } catch {
    n += 1;
  }
}

console.log(n > 0);
