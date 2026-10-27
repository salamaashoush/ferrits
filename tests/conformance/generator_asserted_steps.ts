// A generator's `throw` and `return` called through `!`, which is how code
// typed against `Iterator`, where both are optional, calls them: the method
// call they are once the types are gone, on both kinds of generator.
function* counted(): Generator<number, string, unknown> {
  try {
    yield 1;
    yield 2;
  } finally {
    console.log("sync finally");
  }
  return "end";
}

async function* later(): AsyncGenerator<string, void, unknown> {
  try {
    yield "a";
    yield "b";
  } catch (e) {
    console.log("async caught", (e as Error).message);
    yield "after";
  }
}

function drive(it: Iterator<number, string>): void {
  console.log(it.next().value);
  const r = it.return!("early");
  console.log(r.value, r.done);
}

async function main(): Promise<void> {
  drive(counted());
  const g = counted();
  g.next();
  try {
    g.throw!(new Error("boom"));
  } catch (e) {
    console.log("sync threw", (e as Error).message);
  }
  const a: AsyncIterator<string> = later();
  console.log((await a.next()).value);
  const r = await a.throw!(new Error("stop"));
  console.log(r.value, r.done);
  console.log((await a.return!(undefined)).done);
}
main();
