// tsllvm-refuses: `decodeURI` is lowered where it is called rather than being a function value
// A global in the API table is a lowering, not a symbol. `decodeURI(s)` becomes
// `ts_uri_decode(s, false)`, a helper and a constant the source never wrote, so
// the name on its own has no address to pass. What it used to say was
// "`decodeURI` is not defined. Did you mean `decodeURI`?": the near-miss search
// found the name in the table at distance zero and suggested it back.
function apply(f: (s: string) => string, v: string): string {
  return f(v);
}

console.log(apply(decodeURI, "a%20b"));
