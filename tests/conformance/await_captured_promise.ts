// A promise held in a variable a closure also captures, awaited after
// the task has parked once: the await reads the variable, not its cell.
async function run(): Promise<number> {
  let asking: Promise<number> | undefined;
  let pool: number | undefined;
  const ask = (): Promise<number> => (asking ??= new Promise((r) => setTimeout(() => r(7), 1)));
  for (let i = 0; i < 3; i++) {
    if (!pool) {
      if (!asking) asking = ask();
      pool = await asking;
    }
  }
  return pool ?? 0;
}
console.log(await run());
export {};
