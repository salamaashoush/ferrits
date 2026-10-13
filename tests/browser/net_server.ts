// tsc-diverges: TS2307 -- `ws` is a package this compiler implements rather
// than one it resolves, node having no WebSocket server of its own, so `tsc`
// looks for it in `node_modules` and finds nothing.
// tsc-diverges: TS7006 -- and every listener parameter is then untyped, the
// server having come out of a module `tsc` could not read.
// tsc-diverges: TS2304 -- `ServerSentEvents` is a name this compiler has and
// node does not.
// not-in-conformance: the server the browser fixtures connect to, which runs
// natively for as long as a page needs it and is killed by the gate.
//
// What a page's `WebSocket` and `EventSource` connect to: this project's own
// servers, built natively by the gate and started before the page. It
// prints the two ports it took, the event stream's first and the echo
// socket's second, then serves until it is killed. The stream is
// cross-origin from the page, so it answers the preflight and carries the
// header a browser asks for.
import { serve } from "node:http";
import { WebSocketServer } from "ws";

const dec = new TextDecoder();

const stream = await serve(0, (req) => {
  if (req.method === "OPTIONS") {
    return new Response(null, {
      status: 204,
      headers: {
        "access-control-allow-origin": "*",
        "access-control-allow-headers": "accept, cache-control, last-event-id",
      },
    });
  }
  const events = new ServerSentEvents();
  events.retry(60000);
  events.send("plain");
  events.send("one\ntwo", "tick", "7");
  events.comment("a keep-alive, which dispatches nothing");
  events.send("last", "message", "8");
  // Left open: the page's source closes it from its side, and the gate ends
  // this process.
  const res = events.response();
  res.headers.set("access-control-allow-origin", "*");
  return res;
}, "127.0.0.1");

const echo = new WebSocketServer({ port: 0, host: "127.0.0.1" });
echo.on("connection", (sock) => {
  sock.on("message", (data, isBinary) => {
    if (isBinary) sock.send(data);
    else sock.send(dec.decode(data));
  });
  sock.on("error", () => {});
});
echo.on("listening", () => {
  console.log("ports " + String(stream.port) + " " + String(echo.address().port));
});
