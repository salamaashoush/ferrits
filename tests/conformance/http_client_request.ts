// The rest of `http.ClientRequest`: what it was made to, its head read back
// with the `Host` node adds, the two socket options, `finish`, `setTimeout`
// with its callback, and `abort`, which is `destroy` under node's older name
// and fails the request with node's `socket hang up`.
//
// Everything is node's own API, so bun and node run the same bytes.
import http from "node:http";

const server = http.createServer((req, res) => {
  if (req.url === "/slow") {
    setTimeout(() => res.end("late"), 400);
    return;
  }
  res.end("ok");
});

server.listen(0, "127.0.0.1", () => {
  const port = (server.address() as { port: number }).port;
  const req = http.request({ port, host: "127.0.0.1", path: "/a?b=1", method: "PUT", headers: { "X-Kind": "one" } });
  req.setHeader("Content-Type", "text/plain");
  console.log(req.path, req.method, req.host, req.protocol);
  console.log(req.getHeaderNames(), req.hasHeader("x-kind"), req.getHeaders()["content-type"]);
  console.log(req.headersSent, req.writableEnded, req.destroyed);
  req.setNoDelay(true);
  req.setSocketKeepAlive(true, 1000);
  req.on("finish", () => console.log("finish", req.writableEnded, req.writableFinished));
  req.on("response", (res) => {
    res.resume();
    res.on("end", () => {
      console.log("done", req.reusedSocket);
      const slow = http.get({ port, host: "127.0.0.1", path: "/slow" });
      slow.setTimeout(50, () => {
        console.log("timeout listener");
        slow.abort();
      });
      slow.on("error", (e) => console.log("error", e.message, slow.destroyed, slow.aborted));
      slow.on("close", () => server.close(() => console.log("closed")));
    });
  });
  req.end("body");
});
