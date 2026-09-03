// A synchronous generator walked to the end with arithmetic on what it yields.
//
// A generator used to carry its values as doubles whatever the fixpoint
// decided, on the grounds that a promise does. It is not a promise:
// `ts_gen_yield` takes an `i64`, `ts_gen_value` answers one and the runtime
// never looks at the bits, so both ends are this compiler's and the element
// follows the fixpoint the way an array's does. Before that every integer loop
// over a generator converted on the way out, and the `%` below was a call to
// `fmod` that was half the program.
const N = 2000000;
function* count(n: number): Generator<number> {
  for (let i = 0; i < n; i++) yield i;
}
const start = Date.now();
let s = 0;
for (const v of count(N)) s = (s + v) % 1000003;
console.log("genints:" + (Date.now() - start));
console.log("check:" + s);
