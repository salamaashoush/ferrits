// A `for await` that leaves an async generator before it is done tells it to
// return and waits for that: the generator's `finally` runs before the code
// after the loop. Left by `break`, by `return`, and by a throw out of the
// body; a generator that finishes on its own is not told anything.
const log: string[] = [];

async function* counted(name: string, n: number): AsyncGenerator<number> {
  try {
    for (let i = 0; i < n; i++) yield i;
    log.push(`${name} ran out`);
  } finally {
    await Promise.resolve();
    log.push(`${name} finally`);
  }
}

async function broke(): Promise<void> {
  for await (const i of counted("break", 5)) if (i === 1) break;
  log.push("after break");
}

async function returned(): Promise<number> {
  for await (const i of counted("return", 5)) if (i === 2) return i;
  return -1;
}

async function threw(): Promise<void> {
  try {
    for await (const i of counted("throw", 5)) if (i === 0) throw new Error("out");
  } catch (e) {
    log.push(`caught ${(e as Error).message}`);
  }
}

async function ran(): Promise<void> {
  for await (const _ of counted("whole", 2)) {}
  log.push("after whole");
}

await broke();
log.push(`returned ${await returned()}`);
await threw();
await ran();
console.log(log.join("\n"));

export {};
