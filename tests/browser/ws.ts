// `WebSocket` in a page, which is the page's own socket under the runtime's
// own object.
//
// The gate starts `net_server.ts` natively first and hands this program the
// port, so what is on the other end is this project's own server, and what
// is checked here is `runtime/ws_web.c`: a message each way as bytes and as
// text, `binaryType` deciding what binary arrives as, the close handshake's
// code and reason coming back, a refused connection erroring then closing,
// and the two refusals a page's socket carries by name.

const port = process.argv[2] ?? "0";
const base = `ws://127.0.0.1:${port}`;

let failures = 0;

function check(name: string, got: string, want: string): void {
  const ok = got === want;
  if (!ok) failures++;
  console.log(`${ok ? "ok  " : "FAIL"}  ${name}${ok ? "" : `: ${got} != ${want}`}`);
}

const ws = new WebSocket(`${base}/echo`);
check("a new socket is connecting", `${ws.readyState}`, "0");
ws.binaryType = "arraybuffer";
check("binaryType is what it was set to", ws.binaryType, "arraybuffer");

await new Promise<void>((resolve) => {
  const heard: string[] = [];
  ws.addEventListener("open", () => {
    check("open", `${ws.readyState} ${ws.url}`, `1 ${base}/echo`);
    ws.send("hello");
    ws.send(new Uint8Array([1, 2, 3]));
  });
  ws.addEventListener("message", (ev) => {
    const data = ev.data;
    if (typeof data === "string") {
      heard.push(`text:${data}`);
    } else if (data instanceof ArrayBuffer) {
      heard.push(`bytes:${new Uint8Array(data).join(",")}`);
    } else {
      heard.push("blob");
    }
    if (heard.length === 2) ws.close(1000, "done");
  });
  ws.addEventListener("close", (ev) => {
    check("both messages came back as they were sent", heard.join(" "), "text:hello bytes:1,2,3");
    // The code comes back and the reason does not: the server's answer to a
    // close carries no reason, which is what node's own peer sends and what
    // `runtime/ws.c` decided, so the browser reports the empty string.
    check("and the close carried its code, cleanly", `${ev.code} [${ev.reason}] ${ev.wasClean} ${ws.readyState}`, "1000 [] true 3");
    resolve();
  });
});

// A port nobody listens on: the browser says `error`, then `close` with the
// code for a connection that was never open.
await new Promise<void>((resolve) => {
  const bad = new WebSocket("ws://127.0.0.1:9/nothing");
  let errored = false;
  bad.addEventListener("error", () => {
    errored = true;
  });
  bad.addEventListener("close", (ev) => {
    check("a refused connection errors and then closes", `${errored} ${ev.code} ${ev.wasClean}`, "true 1006 false");
    resolve();
  });
});

// A URL that is not one anywhere. A bare word is not it: a browser reads
// `new WebSocket("nonsense")` as a URL relative to the page, which is the
// page's rule and not this runtime's, and it takes a space in a host.
let syntax = "";
try {
  new WebSocket("ws://[::1");
} catch (e) {
  syntax = (e as Error).name;
}
check("a URL that is not one is a SyntaxError", syntax, "SyntaxError");

let refused = "";
try {
  ws.ping();
} catch (e) {
  refused = (e as Error).name;
}
check("a ping is not a page's to send", refused, "InvalidStateError");

console.log(failures === 0 ? "\nws: ok" : `\nws: ${failures} failed`);
if (failures > 0) process.exit(1);
