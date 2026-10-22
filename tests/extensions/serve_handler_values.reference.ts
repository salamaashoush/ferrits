// engines-only: `serve` is this compiler's, so the same three servers are
// written here against node's own `createServer`, answering what each
// handler in `serve_handler_values.ts` answers.
import http from "node:http";
import type { AddressInfo } from "node:net";

const listen = (answer: (path: string) => string | Promise<string>) =>
  new Promise<http.Server>((done) => {
    const server = http.createServer(async (req, res) => res.end(await answer(req.url ?? "")));
    server.listen(0, "127.0.0.1", () => done(server));
  });
const portOf = (s: http.Server) => (s.address() as AddressInfo).port;
const base = (port: number) => `http://127.0.0.1:${port}`;

const a = await listen((path) => (path === "/later" ? Promise.resolve("later") : "now"));
const b = await listen(() => "wider true");
const c = await listen((path) => (path === "/salama?x=1" ? "absolute" : path));
console.log(await (await fetch(base(portOf(a)) + "/now")).text());
console.log(await (await fetch(base(portOf(a)) + "/later")).text());
console.log(await (await fetch(base(portOf(b)) + "/")).text());
console.log(await (await fetch(base(portOf(c)) + "/salama?x=1")).text());
for (const s of [a, b, c]) {
  s.closeAllConnections();
  s.close();
}
