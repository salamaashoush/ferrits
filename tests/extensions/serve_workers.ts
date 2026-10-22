// `serve({ workers })`: the file runs on each worker thread up to the
// `serve` call, which joins the first thread's socket there, and the first
// thread hands the connections out in turn. What the file does after `serve`
// runs once, on the first thread, and `close` stops every thread.
import { serve } from "node:http";

let made = 0;
made++;
const server = await serve({
  port: 0,
  workers: 4,
  fetch: async (req) => new Response(`${new URL(req.url).pathname} ${made} ${(await req.text()).length}`),
});
console.log("listening once");
const answers = await Promise.all(
  Array.from({ length: 32 }, (_, i) =>
    fetch(`http://127.0.0.1:${server.port}/salama/${i % 4}`, { method: "POST", body: "x".repeat(i) }).then((r) => r.text()),
  ),
);
console.log(answers.join("\n"));
await server.close();
console.log("closed");
