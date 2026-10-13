// `new Response(body)` where the body is one of several things and which is
// known only as the program runs: a string, `null`, `undefined`, bytes, an
// `ArrayBuffer`, a `Blob`, a stream, a `FormData` or a `URLSearchParams`.
// Each is extracted as the standard extracts it, with the media type its
// kind brings, and `null` and `undefined` are a response with no body.
type Body = string | null | undefined | Uint8Array | ReadableStream<Uint8Array> | Blob | ArrayBuffer | FormData | URLSearchParams;

async function show(label: string, body: Body, init?: ResponseInit): Promise<void> {
  const r = new Response(body, init);
  const type = r.headers.get("content-type");
  const shown = type === null ? "null" : type.startsWith("multipart/form-data; boundary=") ? "multipart" : type;
  const has = r.body !== null;
  const text = await r.text();
  console.log(`${label}: ${r.status} type=${shown} has-body=${has} text=${JSON.stringify(shown === "multipart" ? text.includes('name="field"') : text)}`);
}

function stream(): ReadableStream<Uint8Array> {
  return new ReadableStream<Uint8Array>({
    start(c): void {
      c.enqueue(new TextEncoder().encode("from a "));
      c.enqueue(new TextEncoder().encode("stream"));
      c.close();
    },
  });
}

const form = new FormData();
form.append("field", "value");
const buffer = new ArrayBuffer(3);
new Uint8Array(buffer).set([104, 105, 33]);

await show("string", "text");
await show("empty string", "");
await show("null", null);
await show("undefined", undefined);
await show("bytes", new TextEncoder().encode("bytes"));
await show("stream", stream());
await show("blob", new Blob(["blob"], { type: "text/x-blob" }));
await show("untyped blob", new Blob(["blob"]));
await show("buffer", buffer);
await show("form", form);
await show("params", new URLSearchParams("a=1 2&b=%26"));
await show("params, its own type", new URLSearchParams("a=1"), { headers: { "content-type": "text/plain" } });
await show("string, with an init", "made", { status: 201 });

function maybe(text: string | null | undefined): Response {
  return new Response(text);
}
console.log(await maybe("some").text(), maybe(null).body === null, maybe(undefined).body === null);
const direct = new Response(buffer, { status: 202 });
console.log(direct.status, await direct.text());
const params = new Response(new URLSearchParams("q=1"));
console.log(params.headers.get("content-type"), await params.text());
const nothing = new Response(null);
console.log(nothing.status, nothing.body === null, JSON.stringify(await nothing.text()));

export {};
