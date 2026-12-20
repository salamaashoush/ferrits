// An `async` body returning a promise, every turn.
//
//   ./target/release/ferrits build --stats tests/leaks/async_returns_promise.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. The returned
// promise is held across the body's cleanups and the two waits the adoption
// makes, and let go on each way out: settled, rejected, and answering nothing.
export {};
const TURNS = Number(process.argv[2] ?? "500");

async function value(n: number): Promise<number[]> {
  await Promise.resolve();
  if (n % 7 === 0) throw new Error("seventh");
  return [n, n + 1];
}
async function adopted(n: number): Promise<number[]> {
  try {
    return value(n);
  } finally {
    seen++;
  }
}
async function nothing(n: number): Promise<void> {
  await value(n);
}
const forwards = async (n: number) => nothing(n);

let seen = 0;
let failed = 0;
for (let i = 1; i <= TURNS; i++) {
  try {
    seen += (await adopted(i)).length;
    await forwards(i + 1);
  } catch {
    failed++;
  }
}
console.log(seen > 0, failed > 0);
