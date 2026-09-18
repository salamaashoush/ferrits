// `http.request` and `http.get` in node's other two shapes: the options
// written out, `(options[, callback])`, and `(url, options[, callback])`,
// with the callback a one-time `response` listener. Beside them the options
// a client is written with: `auth` as a Basic `Authorization`, `timeout` as
// the `timeout` event, `agent: false` as a connection of the request's own,
// and `signal` as an `AbortError` through `error`.
//
// The named imports beside the namespace one are the other thing pinned
// here: `IncomingMessage` and `ServerResponse` out of `node:http` are the
// types a handler is annotated with in every typed program, and `Server`
// out of the module is `http.Server` and not the `serve` one.
//
// Everything is node's own API, so bun and node run the same bytes.
import http, { IncomingMessage, Server, ServerResponse } from "node:http";

function handle(req: IncomingMessage, res: ServerResponse) {
  const chunks: Buffer[] = [];
  req.on("data", (c) => chunks.push(c));
  req.on("end", () => {
    if (req.url === "/slow") {
      setTimeout(() => res.end("late"), 300);
      return;
    }
    res.writeHead(200, { "content-type": "text/plain", "x-conn": String(req.headers.connection) });
    res.end(
      [
        req.method,
        req.url,
        req.headers.authorization ?? "-",
        req.headers.host?.replace(/:\d+$/, ":<port>"),
        Buffer.concat(chunks).toString(),
      ].join(" "),
    );
  });
}

const server: Server = http.createServer(handle);
server.listen(0, "127.0.0.1", () => {
  const port = (server.address() as { port: number }).port;
  const read = (res: IncomingMessage) =>
    new Promise<string>((resolve) => {
      let s = "";
      res.on("data", (c) => (s += c.toString()));
      res.on("end", () => resolve(`${res.statusCode} ${res.headers["x-conn"]} ${s}`));
    });

  const step1 = () =>
    new Promise<string>((resolve) => {
      const req = http.request(
        { hostname: "127.0.0.1", port, path: "/p?q=1", method: "POST", auth: "me:secret" },
        (res) => read(res).then(resolve),
      );
      req.write("hello ");
      req.end("world");
    });
  const step2 = () =>
    new Promise<string>((resolve) => {
      http.get(`http://127.0.0.1:${port}/ignored`, { path: "/two", agent: false }, (res) => read(res).then(resolve));
    });
  const step3 = () =>
    new Promise<string>((resolve) => {
      const req = http.get({ port, host: "127.0.0.1", path: "/slow", timeout: 50 });
      req.on("timeout", () => {
        resolve("timed out");
        req.destroy();
      });
      req.on("error", () => {});
    });
  const step4 = () =>
    new Promise<string>((resolve) => {
      const ac = new AbortController();
      const req = http.get({ port, host: "127.0.0.1", path: "/slow", signal: ac.signal });
      req.on("error", (e) => resolve(`${e.name}: ${e.message}`));
      ac.abort(new Error("stop"));
    });
  const step5 = () =>
    new Promise<string>((resolve) => {
      const events: string[] = [];
      const req = http.request({ port, host: "127.0.0.1", path: "/five", setHost: false, headers: { host: "custom.example" } });
      req.on("finish", () => events.push("finish"));
      req.on("response", (res) => {
        read(res).then((s) => events.push(s));
      });
      req.on("close", () => resolve(events.join(" | ")));
      req.end();
    });

  step1()
    .then((s) => { console.log(s); return step2(); })
    .then((s) => { console.log(s); return step3(); })
    .then((s) => { console.log(s); return step4(); })
    .then((s) => { console.log(s); return step5(); })
    .then((s) => { console.log(s); server.close(() => console.log("closed", server.listening)); });
});
