// `pipeThrough` takes any pair of a readable and a writable, which is all the
// Streams Standard asks of its argument: a transform asserted to the pair's
// type, and a pair held under an object type of its own.
type Pair<R, W> = { readable: ReadableStream<R>; writable: WritableStream<W> };

async function main(): Promise<void> {
  const packed = new Blob(["hello hello hello hello"]).stream().pipeThrough(new CompressionStream("gzip"));
  const parts: Uint8Array[] = [];
  for await (const chunk of packed) parts.push(chunk);
  const bytes = Buffer.concat(parts);
  const source = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(bytes);
      controller.close();
    },
  });
  const plain = source.pipeThrough(
    new DecompressionStream("gzip") as Pair<Uint8Array, Uint8Array>,
  );
  let text = "";
  const decoder = new TextDecoder();
  for await (const chunk of plain) text += decoder.decode(chunk, { stream: true });
  console.log(text);

  const pair: Pair<string, string> =
    new TransformStream<string, string>({
      transform(chunk, controller) {
        controller.enqueue(chunk.toUpperCase());
      },
    });
  const loud = new ReadableStream<string>({
    start(controller) {
      controller.enqueue("a");
      controller.enqueue("b");
      controller.close();
    },
  }).pipeThrough(pair);
  const out: string[] = [];
  for await (const chunk of loud) out.push(chunk);
  console.log(out.join(""));
}

main();
