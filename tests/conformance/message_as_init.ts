// A `Response` or a `Request` is the init of another, its members read off
// it, and a request's body moved into the one made from it.
const show = (init?: ResponseInit) => console.log(init?.status, init?.statusText, init?.headers instanceof Headers);
const res = new Response("x", { status: 201, statusText: "Made", headers: { a: "1" } });
show(res);
const copy = new Response("y", res);
console.log(copy.status, copy.statusText, copy.headers.get("a"));
const req = new Request("http://example.com/", { method: "POST", body: "b", headers: { h: "v" } });
const again = new Request("http://example.com/x", req);
console.log(again.method, again.headers.get("h"), again.url);
export {};
async function bodies() {
  const src = new Request("http://example.com/", { method: "POST", body: "salama" });
  const moved = new Request("http://example.com/y", src);
  console.log(await moved.text(), src.bodyUsed);
  const r = new Response("ashoush", { status: 202 });
  const r2 = new Response(r.body, r);
  console.log(r2.status, await r2.text());
}
bodies();
