// Documents read at a layout that names some of their properties, kept whole
// and let go of again.
//
//   ./target/release/ferrits build --stats tests/leaks/document_rest.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// A value read out of a document keeps what its type does not declare in a
// record of its own, which is a counted child nothing in the type names: the
// reader makes it, a copy makes another, a store through a view makes one
// where there was none, and each has to go back when the value does. So does
// the one a read leaves half built when the document turns out not to be
// JSON, or not to be the type.
const TURNS = Number(process.argv[2] ?? "500");

interface Manifest {
  name?: string;
  version?: string;
  dependencies?: Record<string, string>;
}
interface Published {
  name: string;
  version: string;
  dependencies?: Record<string, string>;
  os?: string[];
  dist: { tarball: string };
}

function text(i: number): string {
  return JSON.stringify({
    name: "pkg" + String(i),
    private: true,
    scripts: { build: "tsc " + String(i), test: "node --test" },
    version: "1.0." + String(i),
    os: ["linux", "darwin"],
    dependencies: { left: "^1.0.0" },
    keywords: ["a", "b", String(i)],
  });
}

function parse(raw: string): Manifest {
  const value: unknown = JSON.parse(raw);
  if (value === null || typeof value !== "object") throw new Error("not an object");
  return value as Manifest;
}

let sink = 0;
for (let i = 0; i < TURNS; i++) {
  const raw = text(i);
  // The typed reader and the reader over a record, each keeping the rest.
  const doc = JSON.parse(raw) as Manifest;
  const again = parse(raw);
  sink += Object.keys(doc).length + Object.keys(again).length;
  // Edits, which move a name in the record the value keeps.
  doc.version = "2.0.0";
  delete doc.name;
  doc.name = "renamed";
  sink += JSON.stringify(doc).length;
  // Copies, each with a record of its own.
  const copy: Manifest = { ...doc, version: "3.0.0" };
  const both = { ...again, ...copy };
  const { name, ...others } = both;
  const assigned = Object.assign({}, others, { version: "4.0.0" });
  const cloned = structuredClone(assigned);
  sink += (name ?? "").length + Object.keys(cloned).length + JSON.stringify(others).length;
  // A value of no declared properties spread into the layout.
  const loose: any = JSON.parse(raw);
  const taken: Manifest = { name: "first", ...loose };
  const record: Record<string, unknown> = { extra: i, version: "5.0.0" };
  const widened: Manifest = { ...taken, ...record };
  sink += Object.keys(widened).length;
  // The same object under another layout, written through and copied.
  const published = again as Published;
  published.os = ["linux"];
  const out: Published = { ...published, dist: { tarball: "t" + String(i) } };
  sink += out.dist.tarball.length + (out.os?.length ?? 0) + Object.keys(again).length;
  // A document that is not JSON part way through an undeclared value, and
  // one that is not the type, whose half-built record goes back.
  try {
    JSON.parse('{"name":"x","scripts":{"a":[1,2,') as Manifest;
  } catch (e) {
    sink += (e as Error).name.length;
  }
  try {
    JSON.parse('{"extra":{"deep":[1]},"name":7}') as Manifest;
  } catch (e) {
    sink += (e as Error).name.length;
  }
}
console.log("turns:", TURNS, "sink:", sink);
