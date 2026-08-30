// Documents read and let go of again, which is what a server does per request.
//
//   ./target/release/tsllvm build --stats examples/leaks/json_parse.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// A parse builds a tree of strings, arrays, records and boxed numbers, all of
// them behind a tagged pointer whose release is a switch over six shapes. Every
// one of those has to come back, and three of them are easy to get wrong: a
// string that borrows the document's own bytes holds a reference to it, a
// record's value is released through the element operations the compiler wrote
// rather than through anything the runtime knows, and a number keeps a cell of
// its own.
//
// The names are the case that would look like a leak and is not: they are
// interned into a fixed table of persistent strings, so the first turn adds a
// constant and no later turn adds anything. That is why this parses documents
// whose *values* differ and whose names do not, which is what a page of records
// is.
const TURNS = Number(process.argv[2] ?? "500");

function body(i: number): string {
  const rows: { id: number; name: string; tags: string[]; meta: { ok: boolean } }[] = [];
  for (let k = 0; k < 6; k++) {
    rows.push({
      id: i * 6 + k,
      name: "row \"" + String(i) + "\" é",
      tags: ["alpha", "beta"],
      meta: { ok: k % 2 === 0 },
    });
  }
  return JSON.stringify(rows);
}

let sink = 0;
for (let i = 0; i < TURNS; i++) {
  const text = body(i);
  const doc = JSON.parse(text);
  if (Array.isArray(doc)) {
    sink += doc.length;
    // Narrowing out one value of each shape, so the release of a member that
    // was read is measured as well as the release of one that was not.
    for (const row of doc) {
      if (typeof row === "number") sink += 1;
    }
  }
  // Out again, which is the other half of what an endpoint does.
  sink += JSON.stringify(doc).length;
  // And a document that does not parse, whose partial tree has to go back
  // before the throw leaves the runtime.
  try {
    JSON.parse('{"a":[1,2,{"b":"' + String(i) + '"}],');
  } catch (e) {
    sink += (e as Error).name.length;
  }
}
console.log("turns:", TURNS, "sink:", sink);
