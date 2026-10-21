// A union of records has the record of either beside them: a table made where
// the union is wanted takes values of any of them, and a store goes into the
// table the value is.
function collect(multiple: boolean, pairs: [string, string][], key?: string) {
  const results: Record<string, string> | Record<string, string[]> = Object.create(null);
  for (const [name, value] of pairs) {
    if (multiple) {
      if (!(results[name] && Array.isArray(results[name]))) {
        results[name] = [];
      }
      (results[name] as string[]).push(value);
    } else {
      results[name] ??= value;
    }
  }
  return key ? results[key] : results;
}
console.log(collect(true, [["a", "1"], ["a", "2"]]), collect(false, [["a", "1"], ["a", "2"]], "a"));

const singles: Record<string, string> = { a: "x" };
const lists: Record<string, string[]> = { a: ["y"] };
function put(multi: boolean, k: string) {
  const table: Record<string, string> | Record<string, string[]> = multi ? lists : singles;
  table[k] = multi ? ["z"] : "z";
  return table[k];
}
console.log(put(false, "b"), put(true, "b"), singles, lists);

const fresh: Record<string, string> | Record<string, string[]> = {};
fresh["k"] = ["v"];
fresh["j"] = "w";
console.log(fresh);

// A read through one answers what any of its tables holds, the record of
// either's values among them.
type Result = [[string, Record<string, number>][], string[]] | [[string, Record<string, string>][]];
function shown(v: any): string | undefined {
  return typeof v === "number" ? `#${v}` : v;
}
function all(r: Result, i: number): string[] {
  const out: string[] = [];
  const entry = r[0][i];
  if (!entry) return out;
  for (const key of Object.keys(entry[1])) {
    const got = shown(entry[1][key]);
    if (got !== undefined) out.push(got);
  }
  return out;
}
console.log(all([[["h", { id: 0 }]], ["x"]], 0), all([[["h", { name: "s" }]]], 0));
export {};
