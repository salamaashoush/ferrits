export {};

async function later(n: number): Promise<number> {
  return n + 1;
}

const pending: PromiseLike<number> = later(1);

async function main(): Promise<void> {
  console.log(await pending);
}

await main();
