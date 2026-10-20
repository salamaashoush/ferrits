// A union of tuples read by position is a switch over the tag, each member
// answering its own element. Hono's router answers one of two result tuples
// and every request reads `result[0]`, then each handler in it by index.
type Result<T> = [[T, Record<string, number>][], string[]] | [[T, Record<string, string>][]];

function pick(n: number): Result<string> {
  const numbered: [[string, Record<string, number>][], string[]] = [[["a", { x: 1 }], ["c", { z: 3 }]], ["p"]];
  const named: [[string, Record<string, string>][]] = [[["b", { y: "q" }]]];
  return n > 0 ? numbered : named;
}

for (const n of [1, 0]) {
  const r = pick(n);
  const handlers = r[0];
  for (let i = 0; i < handlers.length; i++) {
    console.log(r.length, handlers.length, handlers[i]?.[0]);
  }
}
