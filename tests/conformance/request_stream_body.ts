// bun-diverges: bun builds a request with a stream body and no `duplex`, and
// one with a body and no method, where node refuses both.
// A Request whose init hands it a stream reads its body from the stream,
// and node asks for `duplex: "half"` beside one, as Hono's body limit gives.
const enc = new TextEncoder();
const body = new ReadableStream<Uint8Array>({ start(c) { c.enqueue(enc.encode("sal")); c.enqueue(enc.encode("ama")); c.close(); } });
const init: RequestInit & { duplex: "half" } = { method: "POST", body, duplex: "half" };
const r = new Request("http://example.com/", init as RequestInit);
console.log(r.bodyUsed, await r.text(), r.bodyUsed);
const lit = new Request("http://example.com/", { method: "PUT", body: new ReadableStream({ start(c) { c.enqueue(enc.encode("ashoush")); c.close(); } }), duplex: "half" } as RequestInit);
console.log(await lit.text());
try { new Request("http://example.com/", { method: "POST", body: new ReadableStream({ start(c) { c.close(); } }) } as RequestInit); } catch (e) { console.log((e as Error).name, (e as Error).message); }
try { new Request("http://example.com/", { body: new ReadableStream({ start(c) { c.close(); } }), duplex: "half" } as RequestInit); } catch (e) { console.log((e as Error).name, (e as Error).message); }
export {};
