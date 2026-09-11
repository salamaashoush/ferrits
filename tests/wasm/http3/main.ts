// A WASI 0.3 service, hosted: `echo.wasm` exports `wasi:http/handler`,
// whose `handle` takes a request and answers a response, and `handle` on
// the WASI object is how a program hands it one of its own. The request's
// method, path, headers and body cross into the component as the
// resources `wasi:http/types` declares, and what the component answers
// comes back as an ordinary `Response`: its status, its headers and its
// body, which here names what went in.
//
// The bytes are `echo.wat`, wrapped by wasm-tools:
// `wasm-tools component embed --world wasi:http/service@0.3.0 <wit> echo.wat`
// and then `wasm-tools component new`.
//
// bun-diverges: bun has no `node:wasi` at all, and node's cannot instantiate
// a component either, so `main.reference.ts` beside this is the same
// program written out by hand.
import { WASI } from "node:wasi";
import * as svc from "./echo.wasm";

// `handle` is this compiler's own member: node's `WASI` instantiates no
// component, so its types have no such method, and this is what tells
// tsc about it.
declare module "node:wasi" {
  interface WASI {
    handle(component: unknown, request: Request): Promise<Response>;
  }
}

const wasi = new WASI({ version: "preview1", args: ["svc"], env: {}, preopens: {}, returnOnExit: false });

const first = await wasi.handle(svc, new Request("http://example.com/hello?x=1", { method: "POST", body: "ping", headers: { "x-echo": "back" } }));
console.log(first.status, first.headers.get("content-type"), first.headers.get("x-method"));
console.log(await first.text());

const second = await wasi.handle(svc, new Request("https://example.com:8443/"));
console.log(second.status, second.headers.get("x-method"));
console.log(await second.text());

// The other direction: `proxy.wasm` is a handler that is also a client. It
// sends a request of its own, through `wasi:http/client`, to `/upstream`
// on the authority it was asked for, which here is a server this program
// runs; that goes out through the runtime's own `fetch`, with the loop
// turned inside the call, so the server answers while the component waits.
import http from "node:http";
import * as proxy from "./proxy.wasm";

const server = http.createServer((req, res) => {
  res.setHeader("content-type", "text/plain");
  res.end("hello from " + req.url);
});
await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
const port = (server.address() as { port: number }).port;

const third = await wasi.handle(proxy, new Request(`http://127.0.0.1:${port}/anything`));
console.log(third.status, third.headers.get("x-via"));
console.log(await third.text());
server.close();
