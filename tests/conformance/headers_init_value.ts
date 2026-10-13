// `new Headers(init)` from a value: an array of pairs, a record held in a
// variable, an object of strings, another `Headers`, and a parameter that may
// be any of them or nothing. The entries are appended in the order the value
// lists them, a record's integer-like names first as an object lists its own,
// and what comes back is sorted by name with a repeated name joined.
type Entries = Headers | [string, string][] | Record<string, string>;

function show(label: string, make: () => Headers): void {
  try {
    let line = `${label}:`;
    for (const [k, v] of make()) line += ` [${k}=${v}]`;
    console.log(line);
  } catch (e) {
    console.log(`${label}: ${e instanceof Error ? `${e.name}: ${e.message}` : String(e)}`);
  }
}

const pairs: [string, string][] = [
  ["X-B", "2"],
  ["x-a", "1"],
  ["X-b", "3"],
  ["Set-Cookie", "a=1"],
  ["set-cookie", "b=2"],
];
const record: Record<string, string> = { "Content-Type": "text/html", accept: " */* " };
const object = { "x-object": "o", zeta: "last", alpha: "first" };
show("pairs", () => new Headers(pairs));
show("record", () => new Headers(record));
show("object", () => new Headers(object));

const first = new Headers(pairs);
const second = new Headers(first);
second.set("x-a", "changed");
show("copied", () => second);
show("original", () => first);

function of(init?: Entries): Headers {
  return new Headers(init);
}
show("of pairs", () => of(pairs));
show("of record", () => of(record));
show("of headers", () => of(first));
show("of nothing", () => of());
show("of undefined", () => of(undefined));

show("spread", () => new Headers({ ...record, "x-more": "yes" }));
const name = "x-computed";
show("computed", () => new Headers({ [name]: "c", plain: "p" }));
show("written pairs", () => new Headers([["a", "1"], ["b", "2"]]));
show("no pairs", () => new Headers([]));
show("no names", () => new Headers({}));

const numeric: Record<string, string> = { b: "2", "10": "ten", a: "1", "2": "two" };
show("integer names", () => new Headers(numeric));
const twice: Record<string, string> = { "X-Case": "upper", "x-case": "lower" };
show("two cases", () => new Headers(twice));

const badName: [string, string][] = [["ok", "1"], ["a b", "2"]];
show("bad name", () => new Headers(badName));
const emptyName: Record<string, string> = { "": "x" };
show("empty name", () => new Headers(emptyName));
const badValue: Record<string, string> = { ok: "a\nb" };
show("bad value", () => new Headers(badValue));
