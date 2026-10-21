// `Response`, `Headers` and a body's stream print as node's undici prints
// them: each through its own inspect, so its fields fit a line as a fresh
// object would and a deep one is still printed whole. Printing a body does
// not read it.
console.log(new Response("x", { status: 201, headers: { "a-b": "salama" } }));
console.log(new Response(null));
const r = new Response("y");
await r.text();
console.log(r);
console.log({ res: new Response("z") });
console.log(Response.json({ a: 1 }));
console.log(new Response("s").headers);
const plain = new Response("again");
console.log(plain.bodyUsed);
console.log(plain);
console.log(await plain.text());
console.log({ a: { b: { c: new Response("deep") } } });
export {};
