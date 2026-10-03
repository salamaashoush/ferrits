// A pointer that may be `null` is falsy when it is, as an array, a tuple, a
// record or an object, whichever of `null` and `undefined` its type admits.
type Stamp = [size: string, mtime: string];
const lists: Record<string, [Stamp | null, string]> = { a: [null, "x"], b: [["1", "2"], "y"] };
for (const [path, [stamp, names]] of Object.entries(lists)) {
  if (stamp) continue;
  console.log(path, names, stamp === null);
}
const pick = (n: number): string[] | null => (n > 0 ? ["v"] : null);
const none = pick(0);
const some = pick(1);
console.log(none ? "yes" : "no", !none, Boolean(none), some ? "yes" : "no", !some);
const either = (n: number): { k: number } | null | undefined => (n > 1 ? { k: n } : n > 0 ? null : undefined);
for (const n of [0, 1, 2]) console.log(n, either(n) ? "yes" : "no", either(n) && either(n)!.k);
const parsed: Record<string, string> | null = JSON.parse("null");
console.log(parsed ? "record" : "absent");

// What `&&` keeps of a left that may be absent is the absence, whatever the
// right side is.
interface O { s: string; b: boolean; a: number[] }
const get = (n: number): O | undefined => (n > 0 ? { s: "x", b: false, a: [1] } : undefined);
const getn = (n: number): O | null => (n > 0 ? { s: "", b: true, a: [] } : null);
for (const n of [0, 1]) {
  console.log(get(n) && get(n)!.s, get(n) && get(n)!.b, get(n) && get(n)!.a, getn(n) && getn(n)!.s, getn(n) && getn(n)!.b);
  const v = getn(n) && getn(n)!.a.length;
  console.log(v, typeof v);
}
