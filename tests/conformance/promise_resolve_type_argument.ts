// `Promise.resolve<T>(x)` types `x` against the `T` written, so a literal
// stays a member of the literal union rather than widening to `string`.

type Result = "complete" | "preempted";

function settle(done: boolean): Promise<Result> {
  if (done) return Promise.resolve<Result>("complete");
  return Promise.resolve<Result>("preempted");
}

async function main(): Promise<void> {
  const a = await settle(true);
  const b = await settle(false);
  const n = await Promise.resolve<number>(4);
  const list = await Promise.resolve<Result[]>(["complete"]);
  console.log(a, b, n + 1, list.length, list[0]);
}

void main();
