// A `Request` init that is a value rather than written out at the call. Its
// members are read off it as the standard reads them: the six methods the
// standard normalises are upper-cased and any other is kept as written, a
// method that is no token or is one a request may not use is a `TypeError`,
// a `GET` or a `HEAD` may carry no body, and a body brings the media type
// its kind has unless the headers named one.
async function show(label: string, make: () => Request): Promise<void> {
  try {
    const r = make();
    let line = `${label}: ${r.method} ${r.url} ${r.redirect} ${r.cache} ${r.credentials} ${r.mode} ${r.referrerPolicy} ${r.keepalive}`;
    for (const [k, v] of r.headers) line += ` [${k}=${v}]`;
    console.log(`${line} body=${JSON.stringify(await r.text())}`);
  } catch (e) {
    console.log(`${label}: ${e instanceof Error ? `${e.name}: ${e.message}` : String(e)}`);
  }
}
const url = "http://example.com/a";

const held: RequestInit = {
  method: "post",
  headers: { "X-Held": "1" },
  body: "held",
  redirect: "manual",
  cache: "no-store",
  credentials: "omit",
  mode: "same-origin",
  referrerPolicy: "no-referrer",
  keepalive: true,
};
await show("held", () => new Request(url, held));
function make(input: string | URL, init?: RequestInit): Request {
  return new Request(input, init);
}
await show("no init", () => make(url));
await show("undefined", () => make(url, undefined));
await show("empty", () => make(url, {}));
const choose = (post: boolean): RequestInit => (post ? { method: "PUT", body: "put" } : { headers: { "x-chosen": "get" } });
await show("chosen", () => make(url, choose(true)));
await show("not chosen", () => make(url, choose(false)));

for (const method of ["get", "Head", "post", "PUT", "delete", "options", "PATCH", "PROPFIND", "propfind"]) {
  const init: RequestInit = { method };
  await show(`method ${method}`, () => new Request(url, init));
}
for (const method of ["GET", "HEAD"]) {
  const init: RequestInit = { method, body: "x" };
  await show(`${method} with a body`, () => new Request(url, init));
}
const bodyAlone: RequestInit = { body: "x" };
await show("a body alone", () => new Request(url, bodyAlone));
for (const method of ["a b", "", "CONNECT", "trace", "Track"]) {
  const init: RequestInit = { method };
  await show(`method ${JSON.stringify(method)}`, () => new Request(url, init));
}

const bytes: RequestInit = { method: "POST", body: new TextEncoder().encode("bytes") };
await show("bytes", () => new Request(url, bytes));
const buffer: RequestInit = { method: "POST", body: new TextEncoder().encode("buffer").buffer };
await show("buffer", () => new Request(url, buffer));
const params: RequestInit = { method: "POST", body: new URLSearchParams("a=1&b=2") };
await show("params", () => new Request(url, params));
const blob: RequestInit = { method: "POST", body: new Blob(["blob"], { type: "text/x-blob" }) };
await show("blob", () => new Request(url, blob));
const typed: RequestInit = { method: "POST", body: "typed", headers: { "Content-Type": "text/x-own" } };
await show("its own type", () => new Request(url, typed));
const empty: RequestInit = { method: "POST", body: "" };
await show("an empty body", () => new Request(url, empty));
const none: RequestInit = { method: "POST", body: null };
await show("no body", () => new Request(url, none));
const pairs: RequestInit = { headers: [["X-Pair", "1"], ["x-pair", "2"]] };
await show("pairs", () => new Request(url, pairs));
const badHeader: RequestInit = { headers: [["a b", "1"]] };
await show("a bad header", () => new Request(url, badHeader));

const controller = new AbortController();
const signalled: RequestInit = { signal: controller.signal };
const waiting = new Request(url, signalled);
console.log("aborted before:", waiting.signal.aborted);
controller.abort();
console.log("aborted after:", waiting.signal.aborted);
const unsignalled: RequestInit = { signal: null };
console.log("no signal:", new Request(url, unsignalled).signal.aborted);

export {};
