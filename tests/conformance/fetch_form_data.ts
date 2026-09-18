// A `FormData` body on `fetch`, and `formData()` reading one back off a
// request: the multipart encoding undici writes, under a boundary of its
// shape, with a file's name and media type in its part, a string's line
// endings as CRLF, and the urlencoded form beside it. A body that is
// neither rejects with node's words.
//
// The boundary is made per body, so what is printed about the media type is
// its shape and its length rather than its digits.
//
// Everything is node's own API, so bun and node run the same bytes.
import http from "node:http";

const server = http.createServer((req, res) => {
  const chunks: Buffer[] = [];
  req.on("data", (c) => chunks.push(c));
  req.on("end", () => {
    res.setHeader("content-type", req.headers["content-type"] ?? "");
    res.end(Buffer.concat(chunks));
  });
});

server.listen(0, "127.0.0.1", async () => {
  const port = (server.address() as { port: number }).port;
  const url = `http://127.0.0.1:${port}/`;

  const fd = new FormData();
  fd.append("name", "Salama");
  fd.append("note", "line1\nline2");
  fd.append("file", new File(["hello file"], "hi.txt", { type: "text/plain" }));
  const r = await fetch(url, { method: "POST", body: fd });
  const ct = r.headers.get("content-type") ?? "";
  console.log(ct.startsWith("multipart/form-data; boundary=----formdata-undici-0"), ct.length);
  const back = await r.formData();
  const name = back.get("name");
  const note = back.get("note");
  console.log(typeof name === "string" ? name : "file", typeof note === "string" && note.includes("\r\n"), back.has("missing"));
  const f = back.get("file");
  if (f instanceof File) console.log(f.name, f.type, f.size, await f.text());

  const r2 = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: "a=1&b=x+y&a=2",
  });
  const back2 = await r2.formData();
  console.log(back2.getAll("a"), back2.get("b"));

  const r3 = await fetch(url, { method: "POST", body: "plain" });
  try {
    await r3.formData();
  } catch (e) {
    console.log((e as Error).name, (e as Error).message);
  }
  server.close();
});
