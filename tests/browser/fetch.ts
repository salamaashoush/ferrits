// `fetch` in a page, which is the page's own and not a socket.
//
// It is here rather than under `tests/conformance/` because node cannot run
// it: what it fetches is the page it is running in, and a relative URL has no
// meaning outside one. `just browser` runs it in headless Chrome and holds it
// to the line at the end, the way it holds `golden.ts` to its own.
//
// The server behind the page is `ferrits run`'s, which serves the module, the
// host and the page itself, so `ferrits.js` is a file every browser build has
// beside it and is what there is to ask for.

let failures = 0;

function check(name: string, got: string, want: string): void {
  const ok = got === want;
  if (!ok) failures++;
  console.log(`${ok ? "ok  " : "FAIL"}  ${name}${ok ? "" : `: ${got} != ${want}`}`);
}

{
  const res = await fetch("ferrits.js");
  check("a page fetches what it was served", `${res.status} ${res.ok}`, "200 true");
  check("and the response is basic", res.type, "basic");
  check("with the headers the server sent",
        `${res.headers.get("content-type")}`, "text/javascript");
  const text = await res.text();
  check("and the body it sent", `${text.includes("class Host")}`, "true");
  check("read once", `${res.bodyUsed}`, "true");
}

{
  const res = await fetch("nothing-here.txt");
  check("a missing file is a response and not a failure",
        `${res.status} ${res.ok}`, "404 false");
  await res.text();
}

// A `Request` the program built, which is the other half of the same call:
// everything is read off the message rather than out of an init.
{
  const req = new Request("ferrits.js", { headers: { "x-asked-by": "the fixture" } });
  check("a request carries what it was built with",
        `${req.method} ${req.headers.get("x-asked-by")}`, "GET the fixture");
  const res = await fetch(req);
  check("and fetching one answers the same way", `${res.status}`, "200");
  await res.text();
}

// The body as a stream, which is the page's reader pushed through as it
// arrives rather than a buffer handed over whole.
{
  const res = await fetch("ferrits.js");
  const reader = res.body!.getReader();
  let chunks = 0;
  let bytes = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    chunks++;
    bytes += value!.length;
  }
  check("a body streams", `${chunks > 0}`, "true");
  const whole = await (await fetch("ferrits.js")).text();
  check("and the whole of it arrives", `${bytes === whole.length}`, "true");
}

// An abort, which reaches the page's own `AbortController` through the
// signal the program holds.
{
  const control = new AbortController();
  const promise = fetch("ferrits.js", { signal: control.signal });
  control.abort(new Error("the program stopped it"));
  let said = "";
  try {
    await promise;
  } catch (e) {
    said = (e as Error).message;
  }
  check("an abort stops a fetch", said, "the program stopped it");
}

// A signal already aborted never starts, which is the standard's own rule.
{
  const control = new AbortController();
  control.abort(new Error("never started"));
  let said = "";
  try {
    await fetch("ferrits.js", { signal: control.signal });
  } catch (e) {
    said = (e as Error).message;
  }
  check("and one aborted first never starts", said, "never started");
}

// The objects, which are `message.c`'s here as they are everywhere else: a
// page builds a `Response` with no server under it.
{
  const res = new Response("hello", { status: 201, headers: { "x-made": "here" } });
  check("a response the program built", `${res.status} ${res.headers.get("x-made")}`,
        "201 here");
  check("and its body", await res.text(), "hello");
  const json = Response.json({ a: 1 });
  check("a JSON response", await json.text(), `{"a":1}`);
  const headers = new Headers({ a: "1" });
  headers.append("a", "2");
  check("headers fold a repeat", `${headers.get("a")}`, "1, 2");
}

console.log(failures === 0 ? "\nfetch: ok" : `\nfetch: ${failures} failed`);
if (failures > 0) process.exit(1);
