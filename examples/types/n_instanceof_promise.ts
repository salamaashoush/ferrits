// A promise is a promise at run time whatever it settles on, so the right of
// `instanceof` resolves to a stand-in and any two promises match. The
// narrowing keeps the member the union declared rather than the stand-in,
// which is what makes `await x` answer a `string` on the true side.

async function settled(x: string | Promise<string>): Promise<string> {
  if (x instanceof Promise) {
    return (await x).toUpperCase();
  }
  return x.toUpperCase();
}

async function main(): Promise<void> {
  console.log(await settled("plain"), await settled(Promise.resolve("later")));
  const boxed: unknown = Promise.resolve(1);
  console.log(boxed instanceof Promise);
}

main();
