// A test held in a `const` narrows where the name is tested, where every
// name the test reads is never assigned again.

function satisfies(v: string, range: string): boolean { return v.startsWith(range); }
function pick(own: string | undefined, range: string): [string, boolean] {
  const again = own !== undefined && satisfies(own, range);
  return again ? [own, false] : [range, true];
}
function len(s: string | undefined): number {
  const missing = s === undefined;
  if (missing) return -1;
  return s.length;
}
let later: string | undefined = "x";
const stale = later !== undefined;
later = undefined;
console.log(pick("1.2", "1"), pick(undefined, "2"), len("abc"), len(undefined), stale, later);
