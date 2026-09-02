// tsllvm-refuses: a `never` has no value to bind
type K = "a" | "b";
function f(k: K): number {
  switch (k) {
    case "a": return 1;
    case "b": return 2;
    default: { const n: never = k; return n; }
  }
}
console.log(f("a"));
