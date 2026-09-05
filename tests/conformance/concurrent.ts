function sleep(ms: number): Promise<void> {
  return new Promise<void>((resolve) => { setTimeout(resolve, ms); });
}

async function work(name: string, ms: number): Promise<string> {
  await sleep(ms);
  return name + " after " + ms + "ms";
}

async function main(): Promise<void> {
  const t0 = Date.now();
  const results = await Promise.all([work("a", 60), work("b", 30), work("c", 45)]);
  const elapsed = Date.now() - t0;
  for (const r of results) { console.log(r); }
  // Concurrent, so the total is the slowest task, not the sum.
  console.log("concurrent:", elapsed < 120);

  const one = await Promise.resolve(41);
  console.log("resolve:", one + 1);
}

await main();

// Top-level `await` needs the file to be a module, which `tsc --strict`
// enforces and the engines infer.
export {};
