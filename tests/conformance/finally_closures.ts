// A `finally` is built once on each way out of its `try`, and a loop over a
// union of iterables once per member, so the functions written inside either
// are reached more than once. Each is still one function: the second build
// defined `lambda.N` again and the module failed to assemble.

async function settle(n: number): Promise<number> {
  try {
    if (n > 1) return 1;
  } finally {
    const double = () => n * 2;
    const later = async () => n + 100;
    function* count() {
      yield n;
      yield n + 1;
    }
    function less(): number {
      return n - 1;
    }
    console.log("finally", double(), await later(), [...count()], less());
  }
  return 0;
}

function pick(flag: boolean): number[] | Set<number> {
  return flag ? [1, 2] : new Set([3]);
}

async function main() {
  console.log(await settle(2), await settle(0));
  for (const flag of [true, false]) {
    const tags: Promise<string>[] = [];
    for (const v of pick(flag)) {
      function tag(): string {
        return `v${v}`;
      }
      tags.push((async () => tag())());
    }
    console.log(await Promise.all(tags));
  }
}

main();
