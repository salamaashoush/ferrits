// What a body is, in both directions, and the `Headers` around it.
//
// The Fetch standard calls the outbound half extracting a body, and what it
// extracts is bytes plus a media type that depends on what they came from: a
// string carries `text/plain;charset=UTF-8`, a `URLSearchParams` the form
// encoding, and bytes and a stream none at all. The inbound half is the four
// ways one comes back, of which `json()` is the one that answers a type this
// compiler had to grow: an `unknown`, which is the six shapes a value from
// outside the program can have.
//
// Nothing here is ours, so bun and node run the same bytes and all three have
// to agree. `Headers` iteration is the one part where the shapes differ across
// engines by type rather than by value, so it is read with `for ... of`, which
// destructures an iterator and an array the same way.
//
// Four things that belong to this surface are in
// `examples/extensions/fetch_wire.ts` instead, because bun disagrees with node
// about three of them and `@types/node` has no name for the fourth: the media
// type a string body carries, where `set-cookie` sorts, the one
// `Response.json` sets, and `duplex`.
import http from "node:http";

const server = http.createServer((req, res) => {
  const url = req.url ?? "/";
  if (url === "/json") {
    res.setHeader("content-type", "application/json");
    res.end('{"n":1,"s":"two","a":[1,2,3],"b":true,"z":null,"o":{"in":"side"}}');
    return;
  }
  if (url === "/bad") {
    res.end("{not a document");
    return;
  }
  let body = "";
  req.on("data", (c) => {
    body += new TextDecoder().decode(c);
  });
  req.on("end", () => {
    res.end(
      "ct=" + String(req.headers["content-type"]) +
        " cl=" + String(req.headers["content-length"]) +
        " te=" + String(req.headers["transfer-encoding"]) +
        " body=[" + body + "]",
    );
  });
});

await new Promise<void>((done) => {
  server.listen(0, "127.0.0.1", () => done());
});
const addr = server.address();
const port = typeof addr === "object" && addr !== null ? addr.port : 0;
const base = "http://127.0.0.1:" + String(port);
const enc = new TextEncoder();

// ---------------------------------------------------------- coming back

const doc = await fetch(base + "/json");
console.log("ok", doc.ok, "status", doc.status, "type", doc.headers.get("content-type"));
const v = await doc.json();
// Four tests, which is what reading a field out of an `unknown` costs: it is
// an object, it is not null, it is not an array, and it has the name. `tsc`
// asks for the same four, and `in` is what turns the last one into a field it
// will let you read.
if (typeof v === "object" && v !== null && !Array.isArray(v)) {
  if ("n" in v && "s" in v && "b" in v && "z" in v) {
    console.log("n", v.n, "s", v.s, "b", v.b, "z", v.z);
  }
  if ("a" in v) {
    // Bound to a name first: narrowing follows a variable and not an access
    // path, so `Array.isArray(v.a)` says nothing about the next read of it.
    const a = v.a;
    if (Array.isArray(a)) console.log("a", a.length, a[0], a[2]);
  }
  if ("o" in v) {
    const o = v.o;
    if (typeof o === "object" && o !== null && !Array.isArray(o) && "in" in o) {
      console.log("nested", o.in);
    }
  }
}

// A body that will not parse rejects rather than throwing, and the class is
// node's `SyntaxError` whatever the engine spells the message.
try {
  await (await fetch(base + "/bad")).json();
  console.log("bad parsed, which it should not have");
} catch (e) {
  console.log("bad", e instanceof Error ? e.name : "?");
}

// The bytes under the object that owns them rather than under a view of them,
// which is the whole difference from `bytes()`.
const buf = await (await fetch(base + "/json")).arrayBuffer();
console.log("arrayBuffer", buf.byteLength, new Uint8Array(buf)[0]);

// Two responses over one body, so both may be read.
const twice = await fetch(base + "/json");
const copy = twice.clone();
const first = await copy.text();
const second = await twice.text();
console.log("clone", first === second, first.length);

// ------------------------------------------------------------- going out

async function sent(label: string, r: Response): Promise<void> {
  console.log(label, await r.text());
}

await sent(
  "bytes    ",
  await fetch(base + "/e", { method: "POST", body: enc.encode("raw bytes") }),
);
await sent(
  "buffer   ",
  await fetch(base + "/e", { method: "POST", body: enc.encode("a buffer").buffer }),
);
const params = new URLSearchParams();
params.set("a", "1");
params.set("b", "x y");
await sent("form     ", await fetch(base + "/e", { method: "POST", body: params }));

// ------------------------------------------------------------- the headers

const h = new Headers({ "Z-Last": "1", "a-first": "2", "M-Mid": "3" });
h.append("z-last", "4");
// Sorted by name, the name folded, and a repeat joined by a comma. That order
// is not the one they were added in, which is why it is a sort and not a walk.
for (const [name, value] of h.entries()) console.log("header", name, value);

// A copy, not a second name for one set.
const copied = new Headers(h);
copied.set("a-first", "changed");
console.log("copied", h.get("a-first"), copied.get("a-first"));

// ------------------------------------------------------- a built request

// `new Request(url, init)` is the same object a `Response` is under the other
// type, and it takes the same init, so extracting its body gives it the same
// media type. `fetch` of one reads what it carries rather than an init.
const built = new Request(base + "/e", {
  method: "POST",
  body: "from a request",
  headers: { "x-built": "yes" },
});
console.log("built", built.method, built.url === base + "/e");
console.log("built header", built.headers.get("x-built"));
console.log("built sent", (await (await fetch(built)).text()).includes("[from a request]"));

// What a response says it is. `basic`, which is what a client's answer is, is
// in the wire file: bun says `default` for one.
console.log("type default", new Response("x").type);
console.log("type error", Response.error().type);

// --------------------------------------------------------- the statics

const made = Response.json({ a: 1, b: "two" });
console.log("Response.json", await made.text());
const moved = Response.redirect("http://example.com/x", 302);
console.log("Response.redirect", moved.status, moved.headers.get("location"));
const failed = Response.error();
console.log("Response.error", failed.status, failed.ok);

// A request cancelled before it starts, which rejects with the reason the
// program gave. The reason is written out because node's default and bun's
// disagree about the wording.
const cancelled = new AbortController();
cancelled.abort(new Error("not wanted after all"));
try {
  await fetch(base + "/", { signal: cancelled.signal });
  console.log("abort did nothing");
} catch (e) {
  console.log("abort", e instanceof Error ? e.message : "?");
}

server.close();
