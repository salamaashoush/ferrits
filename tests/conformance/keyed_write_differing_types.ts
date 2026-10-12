// `o[k] = v` where `k` is one of several names whose properties differ in
// type: an optional one beside a required one, a record of literals beside a
// record of strings. The value is what every one of them takes, and each
// branch of the store converts it to its own property.
type Kind = "peer" | "dev";
interface Entry {
  name: string;
  dependencies?: Record<string, string>;
  peers?: Record<string, Kind>;
  frozen: boolean;
  dry?: boolean;
  count: number;
  limit?: number;
}
const MAPS = ["dependencies", "peers"] as const;
const SWITCHES = { "--frozen": "frozen", "--dry": "dry" } as const;
const NUMBERS = ["count", "limit"] as const;

function fill(entry: Entry, from: Record<string, Record<string, string> | undefined>): void {
  for (const field of MAPS) {
    const map = from[field];
    if (map) entry[field] = map as Record<string, Kind>;
  }
}

function flag(entry: Entry, arg: string): void {
  if (Object.hasOwn(SWITCHES, arg)) entry[SWITCHES[arg as keyof typeof SWITCHES]] = true;
}

const entry: Entry = { name: "x", frozen: false, count: 0 };
fill(entry, { dependencies: { a: "1" }, peers: { b: "peer" } });
flag(entry, "--dry");
flag(entry, "--frozen");
flag(entry, "--other");
for (const field of NUMBERS) entry[field] = 7;
console.log(JSON.stringify(entry));
console.log(entry.dependencies?.a, entry.peers?.b, entry.frozen, entry.dry, entry.count, entry.limit);
