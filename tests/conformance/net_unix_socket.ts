// engine-lacks: wasi Unix domain sockets, which `wasi:sockets` does not have
// A `node:net` server and client over a Unix domain socket: the server's
// address is the path, and `setEncoding` turns `data` into text.
import * as net from "node:net";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

// A Unix domain socket, its address the path.
const dir = fs.mkdtempSync(path.join(os.tmpdir(), "net-opts-"));
const sock = path.join(dir, "s.sock");
{
  const server = net.createServer((c) => {
    c.setEncoding("utf8");
    c.on("data", (d) => c.end("echo:" + String(d)));
  });
  await new Promise<void>((done) => server.listen(sock, () => done()));
  console.log("pipe address is the path", server.address() === sock);
  const got = await new Promise<string>((done) => {
    let text = "";
    const c = net.connect(sock, () => c.write("hi"));
    c.setEncoding("utf8");
    c.on("data", (d) => (text += String(d)));
    c.on("end", () => done(text));
  });
  console.log("pipe", got);
  await new Promise<void>((done) => server.close(() => done()));
}
fs.rmSync(dir, { recursive: true, force: true });

