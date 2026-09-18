// `http.Agent`: a pool and its policy. `maxSockets` bounds the connections
// one origin has open, and a request past it waits its turn; `keepAlive`
// decides whether an idle connection is kept and whether the head says so;
// `agent: false` is a connection of the request's own that the head says
// to `close`; and a fresh `new Agent()` neither keeps nor bounds, which node
// spells `Connection: close` for that reason. `globalAgent` keeps.
//
// Everything is node's own API, so bun and node run the same bytes.
import http from "node:http";

let open = 0;
let peak = 0;
const server = http.createServer((req, res) => {
  open++;
  if (open > peak) peak = open;
  setTimeout(() => {
    open--;
    res.end(String(req.headers.connection));
  }, 30);
});

server.listen(0, "127.0.0.1", async () => {
  const port = (server.address() as { port: number }).port;
  const agent = new http.Agent({ keepAlive: true, maxSockets: 2 });
  // `keepAlive`, `scheduling` and `protocol` are node's own readings too,
  // and `@types/node` declares none of them, which is what keeps them out
  // of a file `tsc --strict` has to accept.
  console.log(agent.maxSockets, agent.maxFreeSockets, http.globalAgent.maxSockets);
  const one = (a: http.Agent | false) =>
    new Promise<string>((resolve, reject) => {
      http.get({ port, host: "127.0.0.1", path: "/", agent: a }, (res) => {
        let s = "";
        res.on("data", (c) => (s += c));
        res.on("end", () => resolve(s));
      }).on("error", reject);
    });
  const answers = await Promise.all([one(agent), one(agent), one(agent), one(agent), one(agent)]);
  console.log(answers.join(","), "peak", peak);
  console.log(await one(false));
  const plain = new http.Agent();
  console.log(await one(plain), plain.maxSockets);
  agent.destroy();
  server.close(() => console.log("closed"));
});
