// A call whose result nothing reads, where the call is one that can throw.
//
//   ./target/release/tsllvm build --stats examples/leaks/discarded_results.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// The runtime's convention is that a helper's result belongs to the caller, so
// a value nobody reads still has to be given back. A call that can throw is a
// block's terminator rather than a statement, and the rule that releases a
// stored-and-never-read value only looked at statements, so those results were
// leaked outright: one allocation per call, invisible to `--rc-check` because
// a reference never taken is not a count that went wrong.
//
// `typeof` is what discards a result while still making the call, its answer
// being the static type's word. The same shape reaches every builtin whose
// constructor can refuse its argument.
const TURNS = Number(process.argv[2] ?? "500");

let sink = 0;
for (let i = 0; i < TURNS; i++) {
  sink += (typeof Buffer.alloc(8)).length;
  sink += (typeof Buffer.from("bytes-" + String(i))).length;
  sink += (typeof new Blob([String(i)])).length;
  sink += (typeof new URL("https://example.com/" + String(i))).length;
  sink += (typeof new TextEncoder().encode(String(i))).length;
}
console.log("turns:", TURNS, "sink:", sink);
export {};
