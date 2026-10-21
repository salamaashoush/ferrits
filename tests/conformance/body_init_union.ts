// A union of bodies goes into the platform's union of them member by member,
// a stream at a wider chunk type among them.
type Data = string | ArrayBuffer | ReadableStream | Uint8Array<ArrayBuffer>;
type Body = NonNullable<ConstructorParameters<typeof Response>[0]>;
const make = (body?: Body | null): Response => new Response(body ?? undefined);
async function main() {
  const all: (Data | null)[] = ["text", new TextEncoder().encode("bytes"), new TextEncoder().encode("buf").buffer, null];
  for (const d of all) console.log(JSON.stringify(await make(d).text()));
}
main();
export {};
async function streams() {
  const s = new Response("streamed").body;
  const either: ArrayBuffer | ReadableStream<Uint8Array> | null = Math.random() > 2 ? new ArrayBuffer(1) : s;
  console.log(await make(either).text());
}
streams();
