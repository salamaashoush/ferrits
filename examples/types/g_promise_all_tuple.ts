// tsllvm-refuses: an array literal holds one type
// `Promise.all` over promises of different types. TypeScript answers a tuple
// because its signature captures the argument as one: `all<T extends readonly
// unknown[]>(values: T)`. Here `Promise.all` is a row in the API table and its
// rule reads the argument's type after it is computed, so the array literal is
// typed first and its elements have to agree. Measured and turned down in
// `NEXT-CONCURRENCY.md`: the hint would be a new field on `Member` and a flag
// on `Infer`, and the answer would be a second lowering of `Promise.all`,
// because `ts_promise_all` builds its output with one `TsElemOps` and a tuple
// has one per slot. Promises of one type work, and so do a tuple annotation on
// the array and awaiting each on its own.
async function main(): Promise<void> {
  const [a, b] = await Promise.all([Promise.resolve(1), Promise.resolve("x")]);
  console.log(a + 1, b.length);
}
main();
