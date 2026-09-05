// Overwriting a slot that already holds a counted value. Not part of any
// suite: it answers correctly, and what would be wrong with it is only visible
// in the allocator's numbers.
//
//   ./target/release/tsllvm --stats examples/leaks/container_overwrite.ts -o /tmp/t
//   /tmp/t
//
// `live=` on the last line has to be the same at 50,000 turns as at 100,000.
// A store takes a reference for what arrives; until it also released what was
// already there, each of these leaked its old value, 64 bytes a turn without
// bound. That is the third of the three leaks, and the only one reachable
// without a `throw` or an `await`.
//
// Each line here is a different kind of slot, and they are not the same rule:
//
//   a[0]      an array element, whose type comes from the array
//   o.f       a field, whose type comes from the layout
//   g         a module global
//   cell      a captured variable, which lives in a heap cell
//
// `m.set` is here to stay honest rather than because it was ever wrong: a map
// hands back an interior pointer and `ts_map_insert` releases what it replaces
// itself, so the release pass has to leave that one alone. Releasing it twice
// would be a use after free rather than a leak, which is what `--rc-check` is
// for.

let g: string = "start";

function counter(): () => string {
  let cell = "seed";
  return (): string => {
    cell = "held " + cell.length;
    return cell;
  };
}

const a: string[] = ["seed"];
const o: { f: string } = { f: "seed" };
const m = new Map<string, string>();
m.set("k", "seed");
const next = counter();

const N = Number(process.argv[2] ?? "50000");
for (let i = 0; i < N; i++) {
  a[0] = "value " + i;
  o.f = "value " + i;
  g = "value " + i;
  m.set("k", "value " + i);
  next();
}

console.log(a[0], o.f, g, m.get("k"), next().length > 0);
