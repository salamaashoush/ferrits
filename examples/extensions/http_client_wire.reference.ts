// engines-only: the same program as `http_client_wire.ts`, with the one
// narrowing `@types/node` needs and this compiler rejects.
//
// `net.Socket`'s `data` chunk is `string | Buffer` there, because `setEncoding`
// would make it the first. This runtime has no `setEncoding`, so its chunk is
// bytes and its type says so.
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
      buf += typeof d === "string" ? d : dec.decode(d);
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
