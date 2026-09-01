// bun-diverges: bun appends `;charset=utf-8` to a blob type that names none,
// where node keeps what was written and leaves an unnamed one empty; it joins
// a blob's parts into one chunk where node yields one per part; and its
// inspector quotes a string with `"` where node uses `'`. node is the
// contract.
// `Blob`, from the File API, which WinterTC's Minimum Common API requires and
// which `Response.blob()` was declared and refused by name for want of.
//
// A blob is immutable bytes and a media type, and the two things a program
// does with one are here: hand it to a `Response` as a body, and read a body
// back as one.
//
// The lines worth pinning are the ones a naive implementation gets wrong. A
// blob keeps the parts it was made from, so `stream()` yields one chunk per
// part rather than one chunk for the lot. A slice is one part whatever the
// original was. The type is lower-cased where every byte is one the standard
// allows and empty where any is not, with no check that it is a media type at
// all, which is why `"bad type"` survives and `"a\u00e9b"` does not. And the
// slice indices clamp the way the standard says: negative from the end,
// anything outside to the nearest edge.
const dec = new TextDecoder();
const enc = new TextEncoder();

const b = new Blob(["hello ", "world"], { type: "text/plain" });
console.log(b.size, JSON.stringify(b.type));
console.log(JSON.stringify(await b.text()));
console.log((await b.bytes()).length, (await b.arrayBuffer()).byteLength);

// The three element types the standard allows, each on its own. A mixed array
// is a union this compiler does not have and is refused where it is written.
const fromBytes = new Blob([enc.encode("AB"), enc.encode("CD")]);
console.log(fromBytes.size, JSON.stringify(await fromBytes.text()));
const nested = new Blob([b, fromBytes]);
console.log(nested.size, JSON.stringify(await nested.text()));
const empty = new Blob([] as string[]);
console.log(empty.size, JSON.stringify(empty.type), JSON.stringify(await empty.text()));

// The type, normalised.
console.log(JSON.stringify(new Blob(["x"], { type: "TEXT/Plain" }).type));
console.log(JSON.stringify(new Blob(["x"], { type: "bad type" }).type));
console.log(JSON.stringify(new Blob(["x"], { type: "a\u00e9b" }).type));
console.log(JSON.stringify(new Blob(["x"]).type));

// Slicing, with the standard's clamping and its own type.
const head = b.slice(0, 5);
console.log(head.size, JSON.stringify(head.type), JSON.stringify(await head.text()));
const tail = b.slice(6, 11, "text/html");
console.log(tail.size, JSON.stringify(tail.type), JSON.stringify(await tail.text()));
console.log(b.slice(-5).size, b.slice(2, -2).size, b.slice(100).size, b.slice(5, 2).size);
console.log(JSON.stringify(await b.slice(-5).text()));

// One chunk per part, which is what node answers and what keeping the parts
// is for. A slice is one part, so its stream is one chunk.
async function chunks(blob: Blob): Promise<string[]> {
  const out: string[] = [];
  const reader = blob.stream().getReader();
  for (;;) {
    const step = await reader.read();
    const value = step.value;
    if (value === undefined) {
      break;
    }
    out.push(dec.decode(value));
  }
  return out;
}
console.log(await chunks(b));
console.log(await chunks(nested));
console.log(await chunks(b.slice(0, 8)));

// A body, both ways. The blob's type becomes the response's `content-type`,
// and a body read back as a blob takes the response's.
const answered = new Response(b);
console.log(answered.headers.get("content-type"), JSON.stringify(await answered.text()));
console.log(new Response(new Blob(["x"])).headers.get("content-type"));

const typed = new Response("abc", { headers: { "content-type": "text/x" } });
const back = await typed.blob();
console.log(back.size, JSON.stringify(back.type), JSON.stringify(await back.text()));
const plain = await new Response("hi").blob();
console.log(plain.size, JSON.stringify(plain.type));
const none = await new Response().blob();
console.log(none.size, JSON.stringify(none.type));

// A request's body is the same question asked of the other message.
const posted = new Request("http://example.invalid/", { method: "POST", body: "payload" });
const asked = await posted.blob();
console.log(asked.size, JSON.stringify(asked.type), JSON.stringify(await asked.text()));

// A body is read once, whichever of the readers asks.
const once = new Response("x");
await once.blob();
try {
  await once.blob();
} catch (e) {
  console.log((e as Error).message);
}
export {};
