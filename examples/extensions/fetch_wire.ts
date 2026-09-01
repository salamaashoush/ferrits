// What `fetch` puts on the wire, held against node and node alone.
//
// This is an extension for a reason the other files here are not. Every other
// one is a construct no engine has; this one runs everywhere, and what it
// cannot be is a *conformance* case, because the three engines disagree and
// only one of them is the contract. Node sends `accept-language`,
// `sec-fetch-mode: cors` and `user-agent: node`; bun sends none of those and
// asks for `br` and `zstd` besides. Neither is wrong, and a file printing the
// header block can only ever match one.
//
// So `fetch_wire.reference.ts` beside this is the same program, and what the
// gate compares is this compiler against node. The set and the order below
// were read off node 26 through a raw socket rather than out of its
// documentation, which is the only way to learn them: `host` and `connection`
// first, then whatever the program wrote, then the five the client adds, then
// `content-length` last.
//
// The `content-type` on a string body is the Fetch standard's "extract a body"
// step rather than anything the program asked for, and bytes carry no type at
// all, which is the other half of the same rule.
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

// The three the media type depends on, of which bun agrees with node about
// only the last: a string body carries `text/plain;charset=UTF-8`, a stream
// carries none and is framed as it goes, and `Response.json` sets
// `application/json` where bun sets a charset beside it.
await wire(
  "a string body's media type",
  await fetch(base + "/p", { method: "POST", body: "plain text" }),
);
// `duplex: "half"` is what node asks for beside a streaming body, on the
// reasoning that a program sending one is saying it will not read the response
// first. `@types/node` has no name for it, which is the other reason this is
// not a conformance case.
await wire(
  "a body framed as it goes",
  await fetch(base + "/p", {
    method: "POST",
    duplex: "half",
    body: new ReadableStream({
      start(c) {
        c.enqueue(new TextEncoder().encode("one "));
        c.enqueue(new TextEncoder().encode("two"));
        c.close();
      },
    }),
  }),
);
console.log("--- Response.json's media type");
console.log("  " + String(Response.json({ a: 1 }).headers.get("content-type")));

// Where `set-cookie` sorts, which is the one name iteration keeps a row at a
// time rather than joining: bun puts it after the rest and every browser puts
// it in order.
const cookies = new Headers();
cookies.append("z-last", "1");
cookies.append("set-cookie", "a=1");
cookies.append("set-cookie", "b=2");
console.log("--- set-cookie in order");
for (const [name, value] of cookies.entries()) console.log("  " + name + ": " + value);
console.log("  getSetCookie " + JSON.stringify(cookies.getSetCookie()));

// A `Request` the program built, whose string body carries the same media type
// a `fetch` init's would: extracting a body is one rule and it does not depend
// on which object holds it. bun sets none, which is the same gap it has on the
// init side.
const built = new Request(base + "/p", { method: "POST", body: "from a request" });
console.log("--- a request the program built");
console.log("  content-type " + String(built.headers.get("content-type")));
await wire("that request, sent", await fetch(built));

// What a response a client fetched says it is. `basic` is the standard's word
// for one whose origin the program is allowed to read; bun answers `default`,
// which is what a response nobody fetched is.
console.log("--- what a fetched response says it is");
console.log("  " + (await fetch(base + "/p")).type);

server.close();
