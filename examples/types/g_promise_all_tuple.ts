// tsllvm-refuses: expected `Promise<number>`, found `Promise<string>`
// `Promise.all` over promises of different types. TypeScript answers a tuple
// because its signature captures the argument as one: `all<T extends readonly
// unknown[]>(values: T)`. Here `Promise.all` is a row in the API table and its
// rule reads the argument's type after it is computed, so the array literal is
// typed first and its elements have to agree. Promises of one type work, and
// so does awaiting each on its own.
async function main(): Promise<void> {
  const [a, b] = await Promise.all([Promise.resolve(1), Promise.resolve("x")]);
  console.log(a + 1, b.length);
}
main();
