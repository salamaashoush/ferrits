// engines-only: `serve` is this compiler's, so the same answers come from one
// `createServer` here; what threads answer is not observable in the output.
import http from "node:http";
import type { AddressInfo } from "node:net";

let made = 0;
made++;
const server = await new Promise<http.Server>((done) => {
  const s = http.createServer((req, res) => {
    let body = "";
    req.on("data", (chunk) => (body += chunk));
    req.on("end", () => res.end(`${req.url} ${made} ${body.length}`));
  });
  s.listen(0, "127.0.0.1", () => done(s));
});
const port = (server.address() as AddressInfo).port;
console.log("listening once");
const answers = await Promise.all(
  Array.from({ length: 32 }, (_, i) =>
    fetch(`http://127.0.0.1:${port}/salama/${i % 4}`, { method: "POST", body: "x".repeat(i) }).then((r) => r.text()),
  ),
);
console.log(answers.join("\n"));
server.closeAllConnections();
server.close();
console.log("closed");
