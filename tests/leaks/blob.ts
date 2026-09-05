// Blobs made and let go of again, which is what a body read as one is.
//
//   ./target/release/tsllvm build --stats examples/leaks/blob.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// A blob owns one allocation per part and a string for its type, and the two
// shapes that could go wrong are the ones a slice makes: a slice keeps the
// parts it spans rather than joining them, so one blob becomes several runs,
// and a blob made of blobs takes their parts rather than a copy of the whole.
// Neither is something `--rc-check` can see: a part never freed is not a count
// that goes wrong, it is a block that never comes back.
const TURNS = Number(process.argv[2] ?? "500");
const enc = new TextEncoder();

let sink = 0;
for (let i = 0; i < TURNS; i++) {
  const n = String(i);
  const b = new Blob(["part-" + n + " ", "second ", "third"], { type: "text/plain" });
  sink += b.size;
  sink += (await b.text()).length;
  sink += (await b.bytes()).length;
  sink += (await b.arrayBuffer()).byteLength;

  // A slice that spans two parts, one that spans none, and one with a type of
  // its own.
  const middle = b.slice(3, 12);
  sink += middle.size + (await middle.text()).length;
  sink += b.slice(1000).size;
  sink += b.slice(0, 4, "text/html").type.length;

  // A blob of blobs, which takes their parts.
  const joined = new Blob([b, middle]);
  sink += joined.size;

  // And from bytes, which is the other constructor.
  const bytes = new Blob([enc.encode("a" + n), enc.encode("b")]);
  sink += bytes.size;

  // The stream, read to the end, which is one chunk per part.
  const reader = joined.stream().getReader();
  for (;;) {
    const step = await reader.read();
    const value = step.value;
    if (value === undefined) {
      break;
    }
    sink += value.length;
  }

  // A stream nobody finishes, which is the blob and its stream both going away
  // with bytes still in it.
  const abandoned = b.stream().getReader();
  sink += ((await abandoned.read()).value ?? enc.encode("")).length;

  // Both ways through a message.
  const answered = new Response(b);
  sink += (await answered.text()).length;
  const back = await new Response("body-" + n).blob();
  sink += back.size + back.type.length;
}
console.log("turns:", TURNS, "sink:", sink);
export {};
