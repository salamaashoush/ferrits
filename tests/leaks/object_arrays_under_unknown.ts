// An array of layouts widened into an `unknown`, written out, copied and
// read back, every turn.
//
//   ./target/release/ferrits --stats tests/leaks/object_arrays_under_unknown.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// Each object read out of the array through the `unknown` is put in a box of
// its own for as long as the reader needs one: the writer's is let go of when
// the object is written, and the copy's and the read's go with what they
// answered.
interface Added { name: string; version: string }

const N = Number(process.argv[2] ?? "500");
let seen = 0;

function measure(value: unknown): number {
  const copy = structuredClone(value) as Added[];
  const back = value as Added[];
  return JSON.stringify(value).length + copy.length + back[0]!.name.length;
}

for (let i = 0; i < N; i++) {
  const added: Added[] = [{ name: "a" + i, version: "1" }, { name: "b", version: String(i) }];
  const nested: Added[][] = [added, []];
  seen += measure(added) + JSON.stringify(nested as unknown).length;
}
console.log("seen " + seen);
