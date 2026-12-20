// The same service under bun, through `Bun.serve`, which is bun's fastest path
// to it and is the same shape `hello.ferrits.ts` uses: a handler that takes a
// request and answers a response, with no mutable response object and no event
// state machine. Running bun through `node:http` instead would measure bun's
// emulation of node rather than bun.
//
// `Bun` is not in @types/node, so this file is not one `just conformance`
// type-checks; it is a benchmark fixture and nothing imports it.
declare const Bun: {
  serve(o: { port: number; hostname: string; fetch: (r: Request) => Response }): {
    port: number;
  };
};

const body = "Hello, World!";
const server = Bun.serve({
  port: 0,
  hostname: "127.0.0.1",
  fetch(): Response {
    return new Response(body, { headers: { "content-type": "text/plain" } });
  },
});
console.log("port:" + server.port);
