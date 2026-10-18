// A request whose body arrives in a later read than its head, declared and
// chunked. The `request` listener has returned by then, so `data` and `end`
// wait for the bytes rather than reporting an empty body the moment it does.
import http from "node:http";
import net from "node:net";

const server = http.createServer((req, res) => {
  const chunks: Buffer[] = [];
  req.on("data", (c) => chunks.push(c));
  req.on("end", () => {
    res.end(req.method + " [" + Buffer.concat(chunks).toString() + "]");
  });
});

function send(port: number, head: string, rest: string[]): Promise<string> {
  return new Promise((done) => {
    const s = net.connect(port, "127.0.0.1");
    let got = "";
    s.on("data", (d) => {
      got += d.toString();
    });
    s.on("end", () => done(got.slice(got.indexOf("\r\n\r\n") + 4)));
    s.write(head);
    let i = 0;
    const next = () => {
      if (i === rest.length) return;
      s.write(rest[i++]!);
      setTimeout(next, 20);
    };
    setTimeout(next, 20);
  });
}

server.listen(0, "127.0.0.1", async () => {
  const port = (server.address() as net.AddressInfo).port;
  console.log(await send(port, "POST /a HTTP/1.1\r\nHost: x\r\nContent-Length: 7\r\nConnection: close\r\n\r\n", ["one ", "two"]));
  console.log(await send(port, "PUT /b HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n", ["4\r\none \r\n", "3\r\ntwo\r\n0\r\n\r\n"]));
  server.close();
});
