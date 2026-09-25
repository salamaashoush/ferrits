// A named function handed to `then` or `catch` whose parameter is held
// differently from what the reaction passes: the reaction hands `then` its
// value bare and `catch` its reason as an error, and a function taking an
// `unknown` read either as a tagged word, so `then(show)` printed a number as
// `false` and `catch(report)` stopped on an assertion it had no reason to.
function show(x: unknown): void {
  console.log(typeof x, x);
}
function report(e: unknown): void {
  console.log(e instanceof TypeError, (e as Error).message);
}
function label(x?: number): string {
  return `got ${x}`;
}

await Promise.resolve(42).then(show);
await Promise.resolve("s").then(show);
await Promise.resolve(true).then(show);
console.log(await Promise.resolve(3).then(label));

async function fails(): Promise<number> {
  throw new TypeError("boom");
}
async function failsQuietly(): Promise<void> {
  throw new TypeError("void");
}
await fails().catch(report);
await failsQuietly().catch(report);
await Promise.reject(new TypeError("rejected")).catch(report);

export {};
