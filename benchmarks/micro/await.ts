// One million awaits of an already-resolved promise. Each one currently costs
// a task, a promise, a 128 KB stack from the pool and two context switches.
const N = 1000000;
async function step(x: number): Promise<number> { return x + 1; }
async function main(): Promise<void> {
  const start = Date.now();
  let s = 0;
  for (let i = 0; i < N; i++) { s = await step(s); }
  console.log("await:" + (Date.now() - start));
  console.log("check:" + s);
}
main();
