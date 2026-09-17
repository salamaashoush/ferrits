function src(s: string): string { return s.trim(); }
type Id = string | number;
interface Row { id: Id; pair: [number, string]; level: "low" | "high"; maybe?: number | null; any: unknown; map: Record<string, number[]>; rows: { k: string }[] }
const row = JSON.parse(src('{"id":"x1","pair":[1,"p"],"level":"high","maybe":null,"any":{"z":[1,{"q":null}]},"map":{"a":[1,2],"b":[]},"rows":[{"k":"v"}]}')) as Row;
console.log(row.id, typeof row.id, row.pair[0] + 1, row.pair[1], row.level, row.maybe, JSON.stringify(row.any), row.map["a"], row.rows[0]!.k);
const row2 = JSON.parse(src('{"id":7,"pair":[2,"q"],"level":"low","any":5,"map":{},"rows":[]}')) as Row;
console.log(row2.id, typeof row2.id, row2.maybe, row2.any, "maybe" in row2);
