// A `Response` and its body, which is the whole of what a buffered body is
// away from a socket: a message built from a string or from bytes, read back
// as either, and read exactly once.
//
// Nothing here opens anything, so both engines run it and the comparison is
// byte for byte. What a server does with the same object is in
// `tests/extensions/serve.ts`, which no engine can run at all.
//
// The one rule that is easy to miss: reading a body disturbs it. A body is a
// stream in the standard whether or not anything streamed it, so the second
// `text()` is a rejected promise rather than the same bytes again. The two
// engines word that rejection differently, so what is printed is that it was
// rejected and what `bodyUsed` says, which they agree on.

function toBytes(values: number[]): Uint8Array {
  const out = new Uint8Array(values.length);
  for (let i = 0; i < values.length; i++) out[i] = values[i] ?? 0;
  return out;
}

function show(b: Uint8Array): string {
  let out = "";
  for (const v of b) out += (out.length > 0 ? "," : "") + v;
  return out;
}

// ------------------------------------------------------------ a string body

const hello = new Response("hello");
console.log("string used before:", hello.bodyUsed);
console.log("string text:", await hello.text());
console.log("string used after:", hello.bodyUsed);

// A string body encodes as UTF-8, which is the one encoding the standard has.
// The pound sign is two bytes and the clef is four, so this is also where a
// length in code units and a length in bytes part company.
const wide = new Response("a£€𝄞");
const encoded = await wide.bytes();
console.log("string bytes:", encoded.length, show(encoded));

// ------------------------------------------------------------- a byte body

const raw = new Response(toBytes([104, 101, 108, 108, 111]));
console.log("byte text:", await raw.text());

const roundTrip = new Response(toBytes([0, 127, 128, 255]));
console.log("byte bytes:", show(await roundTrip.bytes()));

// Bytes that are not UTF-8 are not passed through: each maximal invalid
// subpart becomes one U+FFFD, so `c0 af` is two replacements and the `62`
// after a lone `c3` survives.
const broken = new Response(toBytes([0x61, 0xc3, 0x62, 0xc0, 0xaf, 0x63]));
const repaired = await broken.text();
console.log("broken length:", repaired.length);
console.log("broken bytes:", show(await new Response(repaired).bytes()));

// ---------------------------------------------------------- reading it twice

const once = new Response("only once");
console.log("first read:", await once.text());
try {
  await once.text();
  console.log("second read: unreachable");
} catch (e) {
  console.log("second read rejected:", e instanceof Error);
}

// The two forms are one body, so taking it as bytes disturbs it for text too.
const mixed = new Response(toBytes([121, 111]));
console.log("as bytes:", show(await mixed.bytes()));
try {
  await mixed.text();
  console.log("then as text: unreachable");
} catch (e) {
  console.log("then as text rejected:", e instanceof Error);
}

// A message with no body at all is never disturbed, which is why this one may
// be read as many times as it likes and `new Response("")` may not.
const none = new Response();
console.log("no body:", (await none.text()).length, none.bodyUsed);
console.log("no body again:", (await none.text()).length, none.bodyUsed);

const empty = new Response("");
console.log("empty body:", (await empty.text()).length, empty.bodyUsed);

// ---------------------------------------------------------------- a status

console.log("status:", hello.status, raw.status, none.status);

// ------------------------------------------------------------------- an init
//
// `{ status, headers }`, written out at the call. The names are read there
// rather than at run time, so an option this does not have is a compile error
// naming it and a header set costs one `set` per name rather than a layout the
// runtime would have to be handed. The values are ordinary expressions: a
// status a program worked out is as good as one it wrote.

const missing = new Response("gone", { status: 404 });
console.log("status from an init:", missing.status, await missing.text());

const page = new Response("<p>hi</p>", {
  status: 201,
  headers: { "content-type": "text/html", "x-made-by": "a compiler" },
});
console.log("init status:", page.status);
console.log("init type:", page.headers.get("content-type"));
console.log("init header:", page.headers.get("x-made-by"));

// What the second read rejects with, which is a `TypeError` and not the bare
// `Error` a runtime rejection used to carry: `name` is a field a program may
// read, and reading one nothing had filled in crashed rather than answered.
const twice = new Response("hi");
await twice.text();
try {
  await twice.text();
} catch (e) {
  console.log("second read:", e instanceof TypeError, (e as Error).name, (e as Error).message);
}

const computed = 200 + 3;
console.log("computed status:", new Response("see", { status: computed }).status);
console.log("no init:", new Response("plain").status);

export {};
