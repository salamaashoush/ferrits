// An overload set on an `async` function. Every declaration in the set is a
// `function` at the top level and only one of them has a body; the two
// signatures are not what runs, and the spawner an `async` body needs is the
// implementation's alone.
async function twice(n: number, fn: () => void): Promise<void>;
async function twice(n: number, fn: () => Promise<void>): Promise<void>;
async function twice(n: number, fn: () => void | Promise<void>): Promise<void> {
  for (let i = 0; i < n; i++) { await fn(); }
}

async function main(): Promise<void> {
  await twice(2, () => { console.log("sync"); });
  await twice(1, async () => { console.log("async"); });
}
main();
