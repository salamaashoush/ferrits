// bun-diverges: bun's default abort reason reads "The operation was aborted."
// and its timeout's "The operation timed out.", where node's read "This
// operation was aborted" and "The operation was aborted due to timeout".
// Node is the contract.
//
// `fetch`'s init and a built `Request`'s fields: `redirect: "error"` failing
// the request as a redirect's head arrives, `manual` handing it back, the
// standard's policy words kept and answered, `abort()` with no reason and
// `AbortSignal.timeout` carrying node's two errors, a `Request`'s own
// `redirect` and `signal` read by the `fetch` that sends it, and a `Headers`
// walked with `for...of`.
//
// Everything is node's own API, so bun and node run the same bytes.
import http from "node:http";

const server = http.createServer((req, res) => {
  if (req.url === "/redir") {
    res.writeHead(302, { location: "/final" });
    res.end();
    return;
  }
  if (req.url === "/slow") {
    setTimeout(() => res.end("late"), 400);
    return;
  }
  res.setHeader("x-echo", req.url ?? "");
  res.end(req.url);
});

server.listen(0, "127.0.0.1", async () => {
  const port = (server.address() as { port: number }).port;
  const base = `http://127.0.0.1:${port}`;

  const r = new Request(`${base}/x`, {
    method: "POST",
    body: "b",
    redirect: "manual",
    cache: "no-store",
    credentials: "include",
    mode: "same-origin",
    keepalive: true,
    referrer: "about:client",
    referrerPolicy: "no-referrer",
    integrity: "sha256-abc",
  });
  console.log(r.redirect, r.cache, r.credentials, r.mode, r.keepalive, r.referrer, r.referrerPolicy, r.integrity, r.duplex, r.destination, r.signal.aborted);
  const plain = new Request(`${base}/y`);
  console.log(plain.redirect, plain.cache, plain.credentials, plain.mode, plain.keepalive, plain.referrer, JSON.stringify(plain.referrerPolicy), JSON.stringify(plain.integrity));

  const followed = await fetch(`${base}/redir`);
  console.log(followed.status, followed.redirected, followed.url.endsWith("/final"));
  for (const [k, v] of followed.headers) if (k.startsWith("x-")) console.log("header", k, v);
  const manual = await fetch(new Request(`${base}/redir`, { redirect: "manual" }));
  console.log(manual.status, manual.headers.get("location"));
  try {
    await fetch(`${base}/redir`, { redirect: "error" });
  } catch (e) {
    console.log("redirect error", (e as Error).name);
  }

  const ac = new AbortController();
  const p = fetch(new Request(`${base}/slow`, { signal: ac.signal }));
  ac.abort();
  try {
    await p;
  } catch (e) {
    console.log("aborted", (e as Error).name, (e as Error).message);
  }
  try {
    await fetch(`${base}/slow`, { signal: AbortSignal.timeout(50) });
  } catch (e) {
    console.log("timed out", (e as Error).name, (e as Error).message);
  }
  const done = AbortSignal.abort();
  console.log(done.aborted, (done.reason as Error).name);
  server.close();
});
