// The same answer through node's own `http2`, which is event-shaped: a session
// emits a stream, and the stream is responded to and ended.
//
// bun runs this file too. Both implement node's surface here and neither has a
// faster path of its own for HTTP/2, unlike `benchmarks/server`, where each
// engine gets the entry point it prefers.
import { createSecureServer } from "node:http2";
import { CERT, KEY } from "./cert.ts";

const s = createSecureServer({ cert: CERT, key: KEY });
s.on("stream", (stream) => {
  stream.respond({ ":status": 200 });
  stream.end("hello, world");
});
s.listen(Number(process.argv[2]), "127.0.0.1", () => console.log("ready"));
