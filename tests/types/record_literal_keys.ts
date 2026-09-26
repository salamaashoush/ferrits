// `Record` over a set of literal keys is the object type with one required
// property each, as it is to `tsc`: a read is the value's type and never
// `undefined`, a key the program computes from the set reads and writes
// through it, and the value enumerates, prints and spreads as an object.
type Channel = "left" | "right";
const gains: Record<Channel, number> = { left: 0.5, right: 0.75 };

function gain(c: Channel): number {
  return gains[c];
}

function scale(c: Channel, by: number): void {
  gains[c] = gains[c] * by;
}

scale("right", 2);
const total: number = gains.left + gains["right"];
console.log(gain("left"), gain("right"), total);
console.log(Object.keys(gains).join(","), JSON.stringify(gains));
const copy = { ...gains, left: 1 };
console.log(copy.left, copy.right);
for (const [k, v] of Object.entries(gains)) console.log(k, v);

const codes: Record<1 | 2, string> = { 1: "one", 2: "two" };
console.log(codes[1], codes[2]);

const counts: Record<Channel, number> = { left: 0, right: 0 };
const seen: Channel[] = ["left", "right", "right"];
for (const c of seen) counts[c] += 1;
for (const c of seen) counts[c]++;
counts["left"] ??= 9;
console.log(counts.left, counts.right);
