// The server's timeouts, which are node's socket timer: an idle keep-alive
// connection is closed after `keepAliveTimeout` and the second of slack node
// adds, a head that never completes is answered 408 after `headersTimeout`,
// and a connection quiet for `timeout` reaches the server's `timeout`
// listener with its socket, which is then the listener's to destroy.
// `connection` is handed the same socket `req.socket` is.
//
// The clients are raw sockets, so what the server does to a connection is
// visible as the connection closing. Everything is node's own API, so bun
// and node run the same bytes.
import http from "node:http";
import net from "node:net";

const server = http.createServer((req, res) => {
  if (req.url === "/hang") return;
  res.end("ok");
});
server.keepAliveTimeout = 700;
server.headersTimeout = 2500;
console.log(server.keepAliveTimeout, server.timeout, server.headersTimeout, server.requestTimeout);
server.on("connection", (s) => console.log("connection", s.remoteAddress));
server.on("timeout", (s) => {
  console.log("timeout event");
  s.destroy();
});

const idle = (port: number) =>
  new Promise<void>((resolve) => {
    const c = net.connect(port, "127.0.0.1", () => c.write("GET / HTTP/1.1\r\nHost: x\r\n\r\n"));
    let got = "";
    c.on("data", (d) => (got += d.toString()));
    c.on("close", () => {
      console.log("idle closed", got.includes("Keep-Alive: timeout=0"), got.endsWith("ok"));
      resolve();
    });
  });

const partialHead = (port: number) =>
  new Promise<void>((resolve) => {
    const c = net.connect(port, "127.0.0.1", () => c.write("GET /x HTTP/1.1\r\nHost: x\r\n"));
    let got = "";
    c.on("data", (d) => (got += d.toString()));
    c.on("close", () => {
      console.log("head", JSON.stringify(got.split("\r\n")[0]));
      resolve();
    });
  });

const hang = (port: number) =>
  new Promise<void>((resolve) => {
    const c = net.connect(port, "127.0.0.1", () => c.write("GET /hang HTTP/1.1\r\nHost: x\r\n\r\n"));
    c.on("close", () => {
      console.log("hang closed");
      resolve();
    });
  });

server.listen(0, "127.0.0.1", async () => {
  const port = (server.address() as { port: number }).port;
  await idle(port);
  server.setTimeout(900);
  await partialHead(port);
  await hang(port);
  server.close(() => console.log("closed"));
});
