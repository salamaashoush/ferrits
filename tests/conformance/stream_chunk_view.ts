// A stream held at a wider chunk type is the same stream, and a read of it
// converts each chunk from the type it was written as.
const make = (body?: string | ReadableStream | null): Response => new Response(body);
async function main() {
  const src = new Response("salama");
  console.log(await make(src.body).text());
  const s: ReadableStream<any> = new ReadableStream<Uint8Array>({
    start(c) { c.enqueue(new TextEncoder().encode("ashoush")); c.close(); },
  });
  console.log(await new Response(s).text());
  const t: ReadableStream<unknown> = new ReadableStream<string>({
    start(c) { c.enqueue("a"); c.enqueue("b"); c.close(); },
  });
  const reader = t.getReader();
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    console.log(typeof value, value);
  }
  const u: ReadableStream<unknown> = new ReadableStream<string>({
    start(c) { c.enqueue("c"); c.close(); },
  });
  for await (const v of u) console.log(typeof v, v);
}
main();
export {};
