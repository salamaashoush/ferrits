// A global in the API table is a lowering, not a symbol. `decodeURI(s)` becomes
// `ts_uri_decode(s, false)`, a helper and a constant the source never wrote, so
// the name on its own has no address to pass. What is passed is the arrow that
// calls it, written by the loader where the name stands as a value, so it is
// typed by the position like any other arrow and lowered where it is called
// like any other call.
function apply(f: (s: string) => string, v: string): string {
  return f(v);
}

console.log(apply(decodeURI, "a%20b"));
console.log(["a%20b", "c%2Fd"].map(decodeURIComponent).join("|"), [1.5, 2.5].map(Math.floor), typeof decodeURI);
const pick: (n: number) => number = Math.random() < 2 ? Math.ceil : Math.floor;
console.log(pick(1.2));
