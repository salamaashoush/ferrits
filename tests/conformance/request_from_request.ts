// `new Request(request)` and `new Request(request, init)`: the method, the
// target, the headers and the settings of the input, with each member the
// init has laid over them. The init's headers replace the input's rather
// than adding to them, a body the init brings leaves the input's alone, and
// where the init brings none the input's body moves to the new request,
// which leaves the input used and no longer something a request is made
// from.
async function show(label: string, make: () => Request): Promise<void> {
  try {
    const r = make();
    let line = `${label}: ${r.method} ${r.url} ${r.redirect} ${r.cache} ${r.credentials} ${r.mode} ${r.keepalive} ${JSON.stringify(r.integrity)}`;
    for (const [k, v] of r.headers) line += ` [${k}=${v}]`;
    console.log(`${line} body=${JSON.stringify(await r.text())}`);
  } catch (e) {
    console.log(`${label}: ${e instanceof Error ? `${e.name}: ${e.message}` : String(e)}`);
  }
}
const url = "http://example.com/a";

const original = new Request(url, {
  method: "POST",
  headers: { "x-original": "yes", "content-type": "text/x-original" },
  body: "original body",
  redirect: "error",
  credentials: "include",
  keepalive: true,
  integrity: "sha256-abc",
});
await show("copy", () => new Request(original));
console.log("original used:", original.bodyUsed);
await show("copy again", () => new Request(original));

const second = new Request(url, { method: "PUT", headers: { "x-second": "2" }, body: "second body" });
await show("another method", () => new Request(second, { method: "delete" }));
console.log("second used:", second.bodyUsed);

const third = new Request(url, { method: "POST", headers: { "x-third": "3" }, body: "third body", mode: "same-origin" });
await show("another body", () => new Request(third, { body: "replaced", headers: { "x-new": "n" } }));
console.log("third used:", third.bodyUsed);
const held: RequestInit = { headers: [["x-pairs", "p"]], cache: "reload", redirect: "manual" };
await show("a held init", () => new Request(third, held));
console.log("third used:", third.bodyUsed);

function over(input: string | URL | Request, init?: RequestInit): Request {
  return new Request(input, init);
}
await show("a string", () => over(url));
await show("a URL", () => over(new URL("http://example.com/b?q=1"), { method: "POST", body: "to a URL" }));
await show("a request", () => over(new Request(url, { method: "PUT", body: "put" }), { headers: new Headers({ "x-h": "h" }) }));
await show("nothing over", () => over(new Request(url, { headers: { "x-kept": "k" } }), undefined));

await show("a GET over a body", () => new Request(new Request(url, { method: "POST", body: "b" }), { method: "GET" }));
const read = new Request(url, { method: "POST", body: "read once" });
console.log(await read.text());
await show("a body already read", () => new Request(read));
await show("its own body instead", () => new Request(read, { body: "fresh" }));

const controller = new AbortController();
const waiting = new Request(url, { signal: controller.signal });
const following = new Request(waiting);
console.log("aborted before:", waiting.signal.aborted, following.signal.aborted);
controller.abort();
console.log("aborted after:", waiting.signal.aborted, following.signal.aborted);

export {};
