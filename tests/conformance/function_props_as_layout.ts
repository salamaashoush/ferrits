// A function held in an `unknown` and asserted to an object type is read by
// the names that type has, as `f.k` reads each: `name` and `length` it always
// has, a property the program set where it set one, and nothing else. Every
// function is one closure underneath, so one reader serves every signature.
function tally(a: number, b: number): number {
  return a + b;
}
tally.unit = "km";
const arrow = (s: string) => s.length;
let reads = 0;
const counted = Object.defineProperty(() => 1, "hits", {
  get() {
    reads++;
    return reads;
  },
});

function view(u: unknown): string {
  const v = u as { name: string; length: number; unit?: string };
  return `${v.name}/${v.length}/${v.unit ?? "-"}`;
}
console.log(view(tally), view(arrow), view(counted));
console.log("getter reads before", reads);
const h = (counted as unknown) as { hits?: number };
console.log(h.hits, reads);
