// What `Iterator.zip` still holds once the walk is over.
//
//   ./target/release/tsllvm --stats examples/leaks/iterator_zip.ts -o /tmp/t
//   /tmp/t 500 ; /tmp/t 1000
//
// `live=` has to be the same at both sizes.
//
// A step is a tuple or a record laid out where the walk writes it, holding one
// value read out of each source, and the array of steps is what the iterator
// is a snapshot over. So every turn allocates a layout per step and the sources
// have to be let go afterwards; a source snapshotted rather than converted is
// the case to watch, a `Set` being a table the walk cannot index and so one
// that `ts_map_keys` copies first.

const counts = [1, 2, 3, 4, 5];
const names = ["one", "two", "three", "four"];

const turns = Number(process.argv[2] ?? "20000");
let acc = 0;

for (let i = 0; i < turns; i++) {
  for (const [n, name] of Iterator.zip([counts, names])) {
    acc = acc + n + name.length;
  }

  for (const step of Iterator.zipKeyed({ count: counts, name: names })) {
    acc = acc + step.count + step.name.length;
  }

  // A set source, which is copied out of the table before the walk can index
  // it, and a fresh one every turn so the copy is what is being counted.
  const marks = new Set<string>(["a" + i, "b" + i, "c" + i]);
  for (const [n, mark] of Iterator.zip([counts, marks])) {
    acc = acc + n + mark.length;
  }

  // The same through `concat`, which snapshots a set the same way.
  acc = acc + Iterator.concat(marks, names).toArray().length;

  // Held rather than walked, so the array of steps outlives the expression.
  const steps = Iterator.zip([counts, names]).toArray();
  acc = acc + steps.length;
}

console.log("acc:", acc);
export {};
