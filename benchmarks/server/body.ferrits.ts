// load-body: 64
//
// The body case: a POST whose body the handler reads, which is what a form or
// a JSON endpoint does and what the plaintext case deliberately does not.
//
// It measures three things the plaintext case cannot. The framing, which is a
// declared length parsed and the bytes accounted for. The buffer, which for a
// body that arrived with its headers is a borrow and no copy at all. And the
// promise and the task, because reading a body makes the handler `async` and
// there is no shape of this API that does not: `text()` answers a promise
// whatever it already holds. All three engines pay for that in their own way,
// which is what makes the column comparable.
//
// `len:` rather than an echo, so the answer is a fixed size and the number is
// about reading the body rather than about writing it back.
import { serve } from "node:http";

const server = await serve(0, async (req: Request): Promise<Response> => {
  const body = await req.text();
  return new Response("len:" + body.length);
});
console.log("port:" + server.port);
await server.done();
