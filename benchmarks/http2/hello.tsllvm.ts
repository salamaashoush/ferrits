// The server under measurement: `http2.serve`, whose handler is a function from
// a request to a response.
import { listen, createSecureContext } from "node:tls";
import { serve } from "node:http2";
import { CERT, KEY } from "./cert.ts";

const ctx = createSecureContext({ cert: CERT, key: KEY, ALPNProtocols: ["h2"] });
const listener = await listen(Number(process.argv[2]!), "127.0.0.1");
const server = serve(listener, () => new Response("hello, world"), ctx);
console.log("ready", server.port);
await server.done();
