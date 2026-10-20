// An array literal against a union of tuples takes the member of its length,
// whatever its first element is: Hono's routers answer `[[], emptyParam]`
// and `[[]]` where a `Result` of two tuple shapes is wanted.
type Result<T> = [[T, Record<string, number>][], string[]] | [[T, Record<string, string>][]];

function match(kind: number): Result<string> {
  if (kind === 0) return [[], []];
  if (kind === 1) return [[]];
  return [[["h", { id: "7" }]]];
}

for (const kind of [0, 1, 2]) {
  const r = match(kind);
  console.log(r.length, r[0].length);
}
