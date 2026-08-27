// Starting a task and then awaiting it, which is the shape any fan-out has.
const N = 200000;
async function leaf(x: number): Promise<number> { return x * 2; }
async function main(): Promise<void> {
  const start = Date.now();
  let s = 0;
  for (let i = 0; i < N; i++) { const p = leaf(i); s = s + (await p); }
  console.log("spawn:" + (Date.now() - start));
  console.log("check:" + s);
}
main();
