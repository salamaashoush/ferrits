// The headers of a `Response` init as a value: a record held in a variable,
// an array of pairs, another `Headers`, an object of strings, and a
// parameter that may be any of them. Each entry goes through `append` as the
// standard fills a header list, so a name written in two cases is one row,
// `set-cookie` stays apart, a value loses the white space round it, and a
// name or a value that is no header is a `TypeError`. A `content-type` the
// init names replaces the one the body brought.
type Entries = Headers | [string, string][] | Record<string, string>;

function attempt(label: string, make: () => Response): void {
  try {
    const r = make();
    let line = `${label}:`;
    for (const [k, v] of r.headers) line += ` [${k}=${v}]`;
    console.log(line);
  } catch (e) {
    console.log(`${label}: ${e instanceof Error ? `${e.name}: ${e.message}` : String(e)}`);
  }
}

const record: Record<string, string> = { "X-Tea": "pot", "content-type": "text/tea" };
const pairs: [string, string][] = [
  ["Set-Cookie", "a=1"],
  ["set-cookie", "b=2"],
  ["X-Dup", "one"],
  ["x-dup", "two"],
  ["x-trim", "  padded \t"],
];
const built = new Headers(pairs);
built.append("x-late", "yes");
const object = { "x-object": "o", accept: "*/*" };

attempt("record", () => new Response("r", { headers: record }));
attempt("pairs", () => new Response("p", { headers: pairs }));
attempt("headers", () => new Response("h", { headers: built, status: 203 }));
attempt("object", () => new Response("o", { headers: object }));
attempt("spread", () => new Response("s", { headers: { ...record, "x-more": "yes" } }));
const name = "x-computed";
attempt("computed", () => new Response("c", { headers: { [name]: "c" } }));

function either(body: string | null, entries?: Entries): Response {
  return new Response(body, { headers: entries });
}
attempt("either pairs", () => either("e", pairs));
attempt("either record", () => either("e", record));
attempt("either headers", () => either("e", built));
attempt("either none", () => either("e"));
attempt("no body", () => either(null, record));

const held: ResponseInit = { headers: pairs };
attempt("held", () => new Response("held", held));
const typed: ResponseInit = { headers: { "Content-Type": "text/x-own" } };
attempt("own type", () => new Response("typed", typed));
attempt("own type over bytes", () => new Response(new Uint8Array(2), typed));

const kept = new Response("kept", { headers: built });
built.set("x-late", "changed");
console.log("copied:", kept.headers.get("x-late"), built.get("x-late"));

const badName: [string, string][] = [["ok", "1"], ["a b", "2"]];
attempt("bad name", () => new Response("b", { headers: badName }));
const emptyName: Record<string, string> = { "": "x" };
attempt("empty name", () => new Response("b", { headers: emptyName }));
const badValue: Record<string, string> = { ok: "1\r\n2" };
attempt("bad value", () => new Response("b", { headers: badValue }));
