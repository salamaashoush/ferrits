// The plaintext case: one fixed body, no parsing beyond the request line and
// the headers, and keep-alive on, which is what `oha` and every other load
// generator send by default.
//
// The handler is a pure function from a request to a response. There is no
// mutable response object to be half-filled and no event state machine, so
// nothing here outlives the call and the shape monomorphises: the same
// argument NEXT-IO.md makes for building the Web-standard surface as the real
// one and node's `(req, res)` as an adapter over it.
import { serve } from "node:http";

const body = "Hello, World!";

const server = await serve(0, (): Response => new Response(body));
console.log("port:" + server.port);
await server.done();
