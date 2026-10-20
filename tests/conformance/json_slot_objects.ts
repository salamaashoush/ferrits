// A stream, a form and a query are objects whose state is internal slots,
// none of it an own enumerable property and none with a `toJSON`, so each is
// written as `{}`: Hono stringifies a cached body that may be any of them.
const readable = new ReadableStream<string>({ pull(c) { c.close(); } });
const writable = new WritableStream<string>({ write() {} });
const transform = new TransformStream<string, string>({ transform(chunk, c) { c.enqueue(chunk); } });
console.log(JSON.stringify([readable, writable, transform, new FormData(), new URLSearchParams("a=1")]));
console.log(JSON.stringify({ body: readable }));
