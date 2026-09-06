// Maps and sets own keys and values. Both edges must participate in trial
// collection, while acyclic payloads still receive their ordinary releases.
const turns = Number(process.argv[2] ?? "1000");
class Entry {
  values = new Map<string, Entry>();
  keys = new Set<Entry>();
  callbacks = new Map<string, () => number>();
  labels = new Map<string, string>();
  n: number;
  constructor(n: number) { this.n = n; }
}
function make(n: number): Entry {
  const entry = new Entry(n);
  entry.values.set("self", entry);
  entry.keys.add(entry);
  entry.callbacks.set("read", () => entry.n);
  entry.labels.set("name", "entry-" + n);
  return entry;
}
let total = 0;
const held = make(7);
for (let i = 0; i < turns; i++) {
  const entry = make(i);
  total += entry.values.get("self")!.n;
  total += entry.callbacks.get("read")!();
  // Removing a buffered map's last cycle must leave its allocation valid
  // until the collector has discarded its buffered root.
  if (i % 2 === 0) {
    entry.values.clear();
    entry.keys.clear();
    entry.callbacks.clear();
  }
}
console.log(total, held.callbacks.get("read")!(), held.labels.get("name"));
