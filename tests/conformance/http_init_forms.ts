// tsc-diverges: TS2345 -- `new Headers(bad)` hands node a list of the wrong
// length on purpose, which its declarations type out and its constructor throws on.
// The forms a query and a header list are made from beside a string: a
// record, lists of a name and a value, and another of the same kind. A list
// of the wrong length is node's `TypeError` for each. A component written
// through a setter takes a compound operator as a field does, and a
// compression format may be computed.
type CompressionFormat = ConstructorParameters<typeof CompressionStream>[0];
const src = (s: string) => (process.argv.length > 99 ? "" : s);

const fromRecord = new URLSearchParams({ name: "salama", city: "cairo" });
const fromPairs = new URLSearchParams([["a", "1"], ["a", "2"], ["b", "x y"]]);
const fromParams = new URLSearchParams(fromPairs);
fromParams.append("c", "3");
console.log(fromRecord.toString(), fromPairs.toString(), fromParams.toString(), fromPairs.toString());
const rec: Record<string, string> = { q: "ashoush" };
console.log(new URLSearchParams(rec).get("q"));
const lists: [string, string][] = [["x-salama", "1"], ["X-Ashoush", "2"]];
console.log([...new Headers(lists)]);
for (const bad of [[["a"]], [["a", "b", "c"]]]) {
  try {
    new URLSearchParams(bad);
  } catch (e) {
    console.log((e as Error).name, (e as { code?: string }).code, (e as Error).message);
  }
  try {
    new Headers(bad);
  } catch (e) {
    console.log((e as Error).name, (e as Error).message);
  }
}

const url = new URL("http://example.com/a");
url.pathname += "/b";
url.search += "x=1";
url.hash ||= "top";
console.log(url.href);

const format = src("gzip") as CompressionFormat;
const cs = new CompressionStream(format);
const bytes = new Uint8Array(await new Response(new Blob(["salama ".repeat(50)]).stream().pipeThrough(cs)).arrayBuffer());
console.log(bytes[0], bytes[1], bytes.length < 350);
try {
  new CompressionStream(src("zstd") as CompressionFormat);
} catch (e) {
  console.log((e as Error).name, (e as { code?: string }).code, (e as Error).message);
}

const pick = src("m").length > 0 ? (a: string, b: number) => `${a}${b}` : () => "none";
console.log(pick("x", 2));
export {};
