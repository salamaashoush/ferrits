// What `http.request` puts on the wire, held against node and node alone.
//
// It is not the head `fetch` writes, and the difference is the point: node's
// own client writes what the program set first and then `Host`, `Connection`
// and `Content-Length` capitalised, and adds nothing else. `fetch` writes the
// connection's fields first, folded, and adds five of its own. Both were read
// off node 26 through a raw socket, because neither is in its documentation,
// and `runtime/httpc.c` writes both from one renderer.
//
// An extension for the reason `http_wire.ts` is one: a socket's chunk is
// `string | Buffer` to `@types/node` and bytes here, and the reference beside
// this differs by that narrowing alone.
import net from "node:net";
import http from "node:http";

const enc = new TextEncoder();
const dec = new TextDecoder();

// A raw server, so what is printed is the bytes the client wrote and not a
// parse of them.
async function once(label: string, run: (port: number) => Promise<void>): Promise<void> {
  const srv = net.createServer((s) => {
    let buf = "";
    s.on("data", (d) => {
      buf += dec.decode(d as Buffer);
      const at = buf.indexOf("\r\n\r\n");
      if (at < 0) return;
      const m = /content-length: *(\d+)/i.exec(buf.slice(0, at));
      let extra = 0;
      if (m !== null) {
        const g = m[1];
        if (g !== undefined) extra = Number(g);
      }
      if (buf.length < at + 4 + extra) return;
      console.log("--- " + label);
      // The one line that carries a port the kernel chose.
      console.log(buf.replace(/\r\n/g, "\n").replace(/:\d{4,5}/, ":PORT"));
      console.log("---");
      s.write(enc.encode(
        "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nhi",
      ));
      s.end();
    });
  });
  await new Promise<void>((d) => {
    srv.listen(0, "127.0.0.1", () => d());
  });
  const a = srv.address();
  await run(a === null || typeof a === "string" ? 0 : a.port);
  srv.close();
}

function read(req: http.ClientRequest): Promise<void> {
  return new Promise<void>((r) => {
    req.on("response", (res) => {
      res.on("data", () => {});
      res.on("end", () => r());
    });
    req.on("error", () => r());
  });
}

await once("a plain get", async (p) => {
  await read(http.get("http://127.0.0.1:" + String(p) + "/a?b=1"));
});
await once("a body", async (p) => {
  const q = http.request("http://127.0.0.1:" + String(p) + "/x", { method: "POST" });
  const done = read(q);
  q.end("hello");
  await done;
});
await once("headers the program set", async (p) => {
  const q = http.request("http://127.0.0.1:" + String(p) + "/x", {
    method: "PUT",
    headers: { "X-A": "1", "content-type": "application/json" },
  });
  const done = read(q);
  q.end('{"n":1}');
  await done;
});
