// The same service under bun, through `Bun.serve`, which is bun's fastest path
// to it and is the same shape `body.ferrits.ts` uses.
//
// `Bun` is not in @types/node, so this file is not one `just conformance`
// type-checks; it is a benchmark fixture and nothing imports it.
declare const Bun: {
  serve(o: {
    port: number;
    hostname: string;
    fetch: (r: Request) => Promise<Response>;
  }): { port: number };
};

const server = Bun.serve({
  port: 0,
  hostname: "127.0.0.1",
  async fetch(req: Request): Promise<Response> {
    const body = await req.text();
    return new Response("len:" + body.length, {
      headers: { "content-type": "text/plain" },
    });
  },
});
console.log("port:" + server.port);
