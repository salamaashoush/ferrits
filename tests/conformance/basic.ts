async function double(n: number): Promise<number> {
  return n * 2;
}

async function chain(n: number): Promise<number> {
  const a = await double(n);
  const b = await double(a);
  return a + b;
}

async function failing(): Promise<number> {
  throw new Error("boom");
}

async function main(): Promise<void> {
  console.log("start");
  const r = await chain(5);
  console.log("chain(5) =", r);
  let total = 0;
  for (let i = 1; i <= 4; i++) {
    total = total + (await double(i));
  }
  console.log("loop total =", total);
  try {
    await failing();
    console.log("unreachable");
  } catch (e) {
    console.log("caught from async:", (e instanceof Error ? e.message : String(e)));
  }
  console.log("done");
}

await main();

// Top-level `await` needs the file to be a module, which `tsc --strict`
// enforces and the engines infer.
export {};
