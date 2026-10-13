// `fetch(input, init)` where neither is written out at the call: a function
// typed `typeof fetch` forwarding its parameters, an input that is a string,
// a `URL` or a `Request`, and an init held in a variable, chosen by a
// condition or handed through a function. The request is made as
// `new Request(input, init)` makes it, which is the standard's own first
// step.
//
// The wrapper is the shape a program gives a request an agent of its own
// with: `dispatcher` is undici's member of the init, written under an
// assertion. Nothing here sets one, so the request goes out as it would
// without.
import http from "node:http";

const server = http.createServer((req, res) => {
  const chunks: Buffer[] = [];
  req.on("data", (c: Buffer) => chunks.push(c));
  req.on("end", () => {
    if (req.url === "/redir") {
      res.writeHead(302, { location: "/final" });
      res.end();
      return;
    }
    const body = Buffer.concat(chunks).toString();
    const seen = ["x-held", "x-pairs", "x-over", "content-type"]
      .map((n) => `${n}=${String(req.headers[n])}`)
      .join(" ");
    res.end(`${req.method} ${req.url} ${seen} body=${JSON.stringify(body)}`);
  });
});

let agent: object | undefined;
function fetching(): typeof fetch {
  return async (input, init) => {
    return await fetch(input, agent ? ({ ...init, dispatcher: agent } as RequestInit) : init);
  };
}

type Send = (input: string | URL | Request, init?: RequestInit) => Promise<Response>;
async function through(send: Send, input: string | URL | Request, init?: RequestInit): Promise<string> {
  try {
    const r = await send(input, init);
    return `${r.status} ${await r.text()}`;
  } catch (e) {
    return e instanceof Error ? `${e.name}: ${e.message}` : String(e);
  }
}

server.listen(0, "127.0.0.1", async () => {
  const port = (server.address() as { port: number }).port;
  const base = `http://127.0.0.1:${port}`;
  const send = fetching();

  console.log(await through(send, `${base}/plain`));
  console.log(await through(send, new URL(`${base}/url`)));
  console.log(await through(send, new Request(`${base}/request`, { method: "POST", body: "from a request" })));

  const held: RequestInit = { method: "post", headers: { "X-Held": "1" }, body: "held" };
  console.log(await through(send, `${base}/held`, held));
  const pairs: [string, string][] = [["x-pairs", "p"]];
  const built: RequestInit = { method: held.method, headers: pairs, body: "built" };
  console.log(await through(send, `${base}/built`, built));
  const choose = (put: boolean): RequestInit => (put ? { method: "PUT", body: "put" } : { headers: { "x-over": "get" } });
  console.log(await through(send, `${base}/chosen`, choose(true)));
  console.log(await through(send, `${base}/chosen`, choose(false)));
  console.log(await through(send, new Request(`${base}/over`, { method: "POST", body: "kept" }), { headers: { "x-over": "1" } }));
  console.log(await through(fetch, `${base}/direct`, held));

  const manual: RequestInit = { redirect: "manual" };
  const redirected = await fetch(`${base}/redir`, manual);
  console.log(redirected.status, redirected.headers.get("location"));
  const refused: RequestInit = { redirect: "error" };
  console.log(await through(fetch, `${base}/redir`, refused));
  const followed = await send(`${base}/redir`);
  console.log(followed.status, followed.redirected, await followed.text());

  const controller = new AbortController();
  const aborting: RequestInit = { signal: controller.signal };
  controller.abort();
  console.log(await through(send, `${base}/aborted`, aborting));

  const bodyAlone: RequestInit = { body: "x" };
  console.log(await through(send, `${base}/bad`, bodyAlone));
  server.close();
});
