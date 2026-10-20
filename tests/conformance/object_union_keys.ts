// A union of records and layouts is read, enumerated and spread by switching
// on which member the value is: Hono's `HeaderRecord` is a record of one
// header, a record of every named response header and a record of any
// string, and its response code walks one with `for...in` and reads each key
// back through `keyof HeaderRecord`, which names only `Content-Type` while
// the key at run time is whichever the walk is on.
type Mime = "text/plain" | "application/json";
type Named = "Content-Type" | "Cache-Control" | "X-Id";
type HeaderRecord = Record<"Content-Type", Mime> | Record<Named, string | string[]> | Record<string, string | string[]>;

const withDefault = (contentType: string, headers?: HeaderRecord): HeaderRecord => {
  return { "Content-Type": contentType, ...headers };
};

function apply(headers: HeaderRecord): string[] {
  const out: string[] = [];
  for (const k in headers) {
    const v = headers[k as keyof HeaderRecord];
    out.push(`${k}=${typeof v === "string" ? v : v === undefined ? "-" : v.join("|")}`);
  }
  return out;
}

const plain: HeaderRecord = { "Content-Type": "application/json" };
const named: HeaderRecord = { "Content-Type": "a", "Cache-Control": ["x", "y"], "X-Id": "7" };
const any: HeaderRecord = { "X-Custom": "1" };
console.log(apply(plain).join(","));
console.log(apply(named).join(","));
console.log(apply(any).join(","));
console.log(apply(withDefault("text/html", any)).join(","));
console.log(apply(withDefault("text/html")).join(","));
console.log(apply(withDefault("text/html", named)).join(","));
