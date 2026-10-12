// irreconcilable: a slot read as a type it does not hold is a wrong load.
// An assertion is checked where it is written, through a container too: each
// slot of the array is asked whether it holds what the assertion named, and a
// promise is asked where it is awaited. node asks nothing, hands the
// `undefined` on and throws off its first use, or never.
async function find(n: number): Promise<{ name: string } | undefined> {
  return n > 0 ? { name: "n" + n } : undefined;
}

async function main(): Promise<void> {
  const maybe: (string | undefined)[] = ["a", undefined];
  try {
    console.log((maybe as string[]).length);
  } catch (e) {
    console.log("threw", e instanceof TypeError);
  }
  const mixed: (number | string)[] = ["a", 1];
  try {
    console.log((mixed as string[]).length);
  } catch (e) {
    console.log("threw", e instanceof TypeError);
  }
  try {
    const got = await (find(0) as Promise<{ name: string }>);
    console.log(got === undefined);
  } catch (e) {
    console.log("threw", e instanceof TypeError);
  }
}

main();
