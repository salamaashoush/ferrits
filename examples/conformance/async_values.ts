// A promise carries its value as raw bits and reads them back as a double, so
// an async function returning a number the fixpoint holds as an integer has to
// widen it before it is packed. Without that, `return x * 2` arrived as its
// own bit pattern and 6 printed as 3e-323.

async function twice(x: number): Promise<number> { return x * 2; }
async function half(x: number): Promise<number> { return x / 2; }
async function flag(x: number): Promise<boolean> { return x > 1; }
async function name(x: number): Promise<string> { return "n" + String(x); }
async function list(x: number): Promise<number[]> { return [x, x + 1]; }
async function nothing(): Promise<void> { }

async function main(): Promise<void> {
  console.log(await twice(3), await twice(0), await twice(-4));
  console.log(await half(5), await half(4));
  console.log(await flag(2), await flag(0));
  console.log(await name(7), (await list(1)).join(","));
  await nothing();

  // Accumulating across an await is where the bit pattern showed up.
  let s = 0;
  for (let i = 0; i < 5; i++) { s = s + (await twice(i)); }
  console.log("sum:", s);

  // A promise held before it is awaited takes the same path.
  const p = twice(21);
  console.log("held:", await p);

  // Past 2^53 the integer and the double stop agreeing, so this is the edge
  // the widening has to survive rather than silently round.
  console.log("big:", await twice(1000000));

  // Promise.all packs each value the same way.
  const all = await Promise.all([twice(1), twice(2), twice(3)]);
  console.log("all:", all.join(","));

  // The same question asked of `new Promise`, whose `resolve` is a closure
  // over a runtime thunk chosen by what the promise carries. A `boolean` is
  // not a `double` and must not go through the one that packs one: the bits of
  // `1.0` read back as a boolean are zero, so every `new Promise<boolean>`
  // settled `false` whichever way it was resolved.
  const yes = await new Promise<boolean>((res): void => { res(true); });
  const no = await new Promise<boolean>((res): void => { res(false); });
  console.log("new Promise bool:", yes, no);
  const later = await new Promise<boolean>((res): void => {
    setTimeout((): void => { res(true); }, 1);
  });
  console.log("through a timer:", later);
  const raced = await Promise.race([
    new Promise<boolean>((res): void => { setTimeout((): void => { res(true); }, 1); }),
    new Promise<boolean>((res): void => { setTimeout((): void => { res(false); }, 50); }),
  ]);
  console.log("raced:", raced);
  // The other widths still travel intact.
  console.log("num:", await new Promise<number>((res): void => { res(7); }));
  console.log("str:", await new Promise<string>((res): void => { res("s"); }));
}
main();
