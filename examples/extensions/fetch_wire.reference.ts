// The reference for `fetch_wire.ts`, and it is the same program.
//
// That is unusual here and it is the point. Every other reference in this
// directory writes by hand what the extension beside it gets from a construct
// no engine has; this one has nothing to write, because node runs the
// extension unchanged. What makes the pair necessary is that only node is the
// contract: bun sends a different header set, so the file cannot be a
// conformance case, and `test.sh` running this under node is what pins the
// bytes.
import http from "node:http";

const server = http.createServer((req, res) => {
  let body = "";
  req.on("data", (c) => {
    body += new TextDecoder().decode(c);
  });
  req.on("end", () => {
    const lines: string[] = [];
    // Sorted, because a request's fields reach a listener as an object and
    // the order they were written in is not what a program reads back. What
    // the order on the wire is, is `runtime/httpc.c`'s business and the
    // conformance case cannot see it either.
    for (const name of Object.keys(req.headers).sort()) {
      // The one field that carries a port the kernel chose.
      if (name === "host") continue;
      lines.push("  " + name + ": " + String(req.headers[name]));
    }
    res.end(
      req.method + " " + String(req.url) + "\n" + lines.join("\n") +
        "\n  [" + body + "]",
    );
  });
});

await new Promise<void>((done) => {
  server.listen(0, "127.0.0.1", () => done());
});
const addr = server.address();
const port = typeof addr === "object" && addr !== null ? addr.port : 0;
const base = "http://127.0.0.1:" + String(port);

async function wire(label: string, r: Response): Promise<void> {
  console.log("--- " + label);
  console.log(await r.text());
}

await wire("plain get", await fetch(base + "/a?b=1"));
await wire(
  "string body",
  await fetch(base + "/p", { method: "POST", body: "a body" }),
);
await wire(
  "a type the program set",
  await fetch(base + "/p", {
    method: "PUT",
    headers: { "content-type": "application/json", "x-custom": "v" },
    body: '{"n":1}',
  }),
);
await wire(
  "bytes, which carry no type",
  await fetch(base + "/p", {
    method: "PATCH",
    body: new TextEncoder().encode("raw"),
  }),
);
// The three fields this client owns, and what happens to a program that writes
// one anyway. They are not one rule and which is which was read off node.
//
// `host` names the connection that was actually opened, so another one is
// ignored. `connection` is the caller's, which is how a program asks for a
// socket that is not kept.
await wire(
  "a host the program wrote",
  await fetch(base + "/p", { headers: { host: "elsewhere" } }),
);
await wire(
  "a connection the program wrote",
  await fetch(base + "/p", { headers: { connection: "close" } }),
);

// `content-length` and `transfer-encoding` frame the body, so a program
// writing either is describing the message: node refuses the request rather
// than putting two framings on one wire. This is the half bun does not do at
// all, which is the other reason the file is here and not in conformance.
//
// The name rather than the message, because node puts the reason on `cause`
// and there is one `Error` here.
async function refused(label: string, run: () => Promise<Response>): Promise<void> {
  try {
    const r = await run();
    console.log("--- " + label + "\n" + (await r.text()));
  } catch (e) {
    console.log("--- " + label + "\n  refused " + (e instanceof Error ? e.name : "?"));
  }
}

await refused("a length that agrees", () =>
  fetch(base + "/p", { method: "POST", headers: { "content-length": "1" }, body: "x" }));
await refused("a length that does not", () =>
  fetch(base + "/p", { method: "POST", headers: { "content-length": "999" }, body: "x" }));
await refused("an encoding the client decides", () =>
  fetch(base + "/p", { method: "POST", headers: { "transfer-encoding": "chunked" }, body: "x" }));

server.close();
