// A handler held in a `const` rather than written at the call, answering a
// response or a promise of one, and one taking more parameters than the
// server passes, as `app.fetch` does: each crosses through an adapter that
// keeps what it answers alive. A server's `Request.url` is absolute.
import { serve } from "node:http";

const either = (req: Request): Response | Promise<Response> =>
  new URL(req.url).pathname === "/later" ? Promise.resolve(new Response("later")) : new Response("now");
const wider = (req: Request, env?: unknown): Response => new Response(`wider ${env === undefined}`);

const a = await serve(0, either);
const b = await serve(0, wider);
const base = (port: number) => `http://127.0.0.1:${port}`;
console.log(await (await fetch(base(a.port) + "/now")).text());
console.log(await (await fetch(base(a.port) + "/later")).text());
console.log(await (await fetch(base(b.port) + "/")).text());
const c = await serve(0, (req) => new Response(req.url === `http://${req.headers.get("host")}/salama?x=1` ? "absolute" : req.url));
console.log(await (await fetch(base(c.port) + "/salama?x=1")).text());
await a.close();
await b.close();
await c.close();
