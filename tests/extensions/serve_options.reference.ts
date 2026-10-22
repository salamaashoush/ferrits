// engines-only: `serve` is this compiler's, so the two servers in
// `serve_options.ts` are written here against node's own `createServer`.
import http from "node:http";
import type { AddressInfo } from "node:net";

const listen = (answer: (req: http.IncomingMessage, body: string) => string) =>
  new Promise<http.Server>((done) => {
    const server = http.createServer((req, res) => {
      let body = "";
      req.on("data", (chunk) => (body += chunk));
      req.on("end", () => res.end(answer(req, body)));
    });
    server.listen(0, "127.0.0.1", () => done(server));
  });
const portOf = (s: http.Server) => (s.address() as AddressInfo).port;

const a = await listen((req) => "held " + req.url);
const b = await listen((req, body) => `${req.method} ${req.url} ${body}`);
console.log(await (await fetch(`http://127.0.0.1:${portOf(a)}/salama`)).text());
console.log(await (await fetch(`http://127.0.0.1:${portOf(b)}/ashoush`, { method: "POST", body: "body" })).text());
for (const s of [a, b]) {
  s.closeAllConnections();
  s.close();
}
