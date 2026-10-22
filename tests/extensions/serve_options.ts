// `serve` with its options as one object, which is the shape Bun's `serve`
// and `@hono/node-server` take: `fetch` is the handler, a function held in a
// value as well as one written there, and the port may be worked out.
import { serve } from "node:http";

const answer = (req: Request) => new Response("held " + new URL(req.url).pathname);
const ports = [0, 0];
const a = await serve({ port: ports[0], fetch: answer });
const b = await serve({
  hostname: "127.0.0.1",
  port: ports[1],
  fetch: async (req) => new Response(`${req.method} ${new URL(req.url).pathname} ${await req.text()}`),
});
console.log(await (await fetch(`http://127.0.0.1:${a.port}/salama`)).text());
console.log(await (await fetch(`http://127.0.0.1:${b.port}/ashoush`, { method: "POST", body: "body" })).text());
await a.close();
await b.close();
