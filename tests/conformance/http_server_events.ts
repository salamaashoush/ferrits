// The rest of node's two message surfaces, and the server's `close`: a
// chunked request with trailers, `headersDistinct`, the socket a message
// arrived on, `res.req`, `writeEarlyHints`,
// `addTrailers`, and the order of `end`'s callback, `finish` and the two
// `close` events, which is node's and is not the order the calls were made.
//
// The client is a raw socket so the bytes a response is made of are visible,
// with the `Date` line folded away.
//
// Everything is node's own API, so bun and node run the same bytes.
import http from "node:http";
import net from "node:net";

const server = http.createServer((req, res) => {
  const chunks: Buffer[] = [];
  req.on("data", (c) => chunks.push(c));
  req.on("end", () => {
    console.log("body", Buffer.concat(chunks).toString());
    console.log("trailers", req.trailers, req.rawTrailers);
    console.log("distinct", req.headersDistinct["x-a"], req.headers["x-a"]);
    console.log("socket", req.socket === res.socket, req.socket.remoteAddress, (req.socket.remotePort ?? 0) > 0, req.readableEnded, req.complete);
    console.log("res.req", res.req.url, res.req.method);
    res.setHeader("X-One", "1");
    res.setHeader("Set-Cookie", "a=1");
    console.log("names", res.getHeaderNames());
    res.writeEarlyHints({ link: ["</a.css>; rel=preload; as=style", "</b.js>; rel=preload; as=script"] });
    res.on("finish", () => console.log("res finish", res.writableFinished));
    res.on("close", () => console.log("res close", res.closed));
    req.on("close", () => console.log("req close"));
    res.write("part1,", () => console.log("write cb"));
    res.addTrailers({ "X-Check": "done" });
    res.end("part2", () => console.log("end cb", res.writableEnded, res.writableFinished));
  });
});

server.on("close", () => console.log("server close event"));
server.listen(0, "127.0.0.1", () => {
  const port = (server.address() as { port: number }).port;
  const c = net.connect(port, "127.0.0.1", () => {
    c.write(
      "POST /path HTTP/1.1\r\nHost: x\r\nX-A: 1\r\nX-A: 2\r\nTransfer-Encoding: chunked\r\nTrailer: X-T\r\n\r\n" +
        "5\r\nhello\r\n1\r\n!\r\n0\r\nX-T: tv\r\n\r\n",
    );
  });
  let got = "";
  c.on("data", (d) => {
    got += d.toString();
    if (got.includes("done\r\n\r\n")) c.end();
  });
  c.on("end", () => {
    console.log(got.split("\r\n").filter((l) => !l.startsWith("Date:")).join("|"));
    server.close(() => console.log("server closed", server.listening));
  });
});
