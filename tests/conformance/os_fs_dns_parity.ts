// Wave 5A conformance: os.networkInterfaces, fs.openAsBlob(Sync),
// fs.promises.{constants, mkdtempDisposable, lchmod, watch},
// FileHandle.{readLines, readableWebStream}, and dns.promises.{resolveNaptr, resolveCaa}.

import * as os from "node:os";
import * as fs from "node:fs";
import * as fsp from "node:fs/promises";
import * as path from "node:path";
import * as dgram from "node:dgram";
import dns from "node:dns/promises";

async function main() {
  // 1. os.networkInterfaces()
  const nics = os.networkInterfaces();
  console.log("lo iface:", nics["lo"]);

  // 2. fs.promises.constants
  console.log(
    "fsp.constants:",
    fsp.constants.F_OK,
    fsp.constants.R_OK,
    fsp.constants.W_OK,
    fsp.constants.X_OK,
    fsp.constants.COPYFILE_EXCL,
  );

  // 3. fs.promises.mkdtempDisposable (explicit + [Symbol.asyncDispose])
  const tmpBase = path.join(os.tmpdir(), "ferrits-w5a-");
  const dir = await fsp.mkdtempDisposable(tmpBase);
  const autoPath = dir.path;
  try {
    console.log("mkdtemp exists inside:", fs.existsSync(autoPath));
    const f = path.join(autoPath, "hello.txt");
    await fsp.writeFile(f, "line1\nline2\r\nline3");

    // 4. fs.openAsBlobSync & fs.openAsBlob
    const bSync = fs.openAsBlobSync(f, { type: "text/plain" });
    console.log("openAsBlobSync:", bSync.size, bSync.type, await bSync.text());
    const bAsync = await fs.openAsBlob(f);
    console.log("openAsBlob:", bAsync.size, bAsync.type, await bAsync.text());

    // 5. FileHandle.readLines & readableWebStream
    const fh1 = await fsp.open(f, "r");
    const lines: string[] = [];
    for await (const line of fh1.readLines()) lines.push(line);
    await fh1.close();
    console.log("readLines:", lines);

    const fh2 = await fsp.open(f, "r");
    const parts: string[] = [];
    for await (const chunk of fh2.readableWebStream()) {
      parts.push(Buffer.from(chunk).toString("utf8"));
    }
    await fh2.close();
    console.log("readableWebStream:", JSON.stringify(parts.join("")));

    // 6. fs.promises.watch with AbortController
    const ac = new AbortController();
    const watchEvents: string[] = [];
    const watchDone = (async () => {
      try {
        for await (const ev of fsp.watch(f, { signal: ac.signal })) {
          watchEvents.push(ev.eventType);
          ac.abort();
        }
      } catch (e) {
        console.log("watch abort:", (e as Error).name);
      }
    })();
    setTimeout(() => {
      fs.writeFileSync(f, "updated");
    }, 30);
    await watchDone;
    console.log("watch got event:", watchEvents.length >= 1);
  } finally {
    await dir[Symbol.asyncDispose]();
  }
  console.log("mkdtemp removed after using:", !fs.existsSync(autoPath));

  // 7. fs.promises.lchmod on Linux
  try {
    await fsp.lchmod("/tmp/nonexistent-ferrits", 0o644);
  } catch (e) {
    console.log("lchmod err:", (e as { code?: string }).code);
  }

  // 8. dns.promises.resolveNaptr & resolveCaa against a local mock UDP server
  const server = dgram.createSocket("udp4");
  const port = await new Promise<number>((resolve) => {
    server.on("listening", () => {
      resolve(server.address().port);
    });
    server.bind(0, "127.0.0.1");
  });

  server.on("message", (msg: Buffer, rinfo) => {
    // Parse QNAME end
    let p = 12;
    while (p < msg.length && msg[p]! !== 0) p += 1 + msg[p]!;
    p += 1; // null terminator
    const qtype = (msg[p]! << 8) | msg[p + 1]!;
    const qEnd = p + 4;

    const header = Buffer.alloc(12);
    header[0] = msg[0]!;
    header[1] = msg[1]!;
    header[2] = 0x81; // QR=1, RD=1
    header[3] = 0x80; // RA=1, NOERROR
    header[5] = 1; // QDCOUNT=1
    header[7] = 1; // ANCOUNT=1

    const question = msg.subarray(12, qEnd);
    let rdata: Buffer;
    if (qtype === 35) {
      // NAPTR: order=100, pref=10, flags="S", service="SIP+D2U", regexp="", replacement="."
      const f = Buffer.from("S");
      const s = Buffer.from("SIP+D2U");
      const r = Buffer.from("");
      rdata = Buffer.alloc(4 + 1 + f.length + 1 + s.length + 1 + r.length + 1);
      rdata[0] = 0;
      rdata[1] = 100;
      rdata[2] = 0;
      rdata[3] = 10;
      let o = 4;
      rdata[o++] = f.length;
      f.copy(rdata, o);
      o += f.length;
      rdata[o++] = s.length;
      s.copy(rdata, o);
      o += s.length;
      rdata[o++] = r.length;
      o += r.length;
      rdata[o] = 0; // root "."
    } else {
      // CAA (257): flags=0, tag="issue", value="letsencrypt.org"
      const tag = Buffer.from("issue");
      const val = Buffer.from("letsencrypt.org");
      rdata = Buffer.alloc(2 + tag.length + val.length);
      rdata[0] = 0;
      rdata[1] = tag.length;
      tag.copy(rdata, 2);
      val.copy(rdata, 2 + tag.length);
    }

    const ansHead = Buffer.alloc(12);
    ansHead[0] = 0xc0;
    ansHead[1] = 0x0c; // pointer to QNAME at offset 12
    ansHead[2] = (qtype >> 8) & 0xff;
    ansHead[3] = qtype & 0xff;
    ansHead[5] = 1; // IN
    ansHead[9] = 60; // TTL=60
    ansHead[10] = (rdata.length >> 8) & 0xff;
    ansHead[11] = rdata.length & 0xff;

    const reply = Buffer.concat([header, question, ansHead, rdata]);
    server.send(reply, rinfo.port, rinfo.address);
  });

  dns.setServers([`127.0.0.1:${port}`]);
  const naptr = await dns.resolveNaptr("example.test");
  console.log("naptr:", naptr);
  const caa = await dns.resolveCaa("example.test");
  console.log("caa:", caa);
  server.close();
}

main();
