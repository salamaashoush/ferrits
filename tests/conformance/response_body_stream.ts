// A `Response` over a stream that is still being filled when its body is
// asked for: the read waits for the stream to end, as it does for a body
// arriving from the network.
async function main(): Promise<void> {
  const packed = new Blob(["hello hello hello hello"]).stream().pipeThrough(new CompressionStream("gzip"));
  const bytes = new Uint8Array(await new Response(packed).arrayBuffer());
  console.log(bytes.length > 10, bytes[0], bytes[1]);

  const round = new Blob([bytes]).stream().pipeThrough(new DecompressionStream("gzip"));
  const answer = new Response(round);
  console.log(answer.bodyUsed);
  const text = answer.text();
  console.log(answer.bodyUsed);
  console.log(await text);

  let late: ReadableStreamDefaultController<Uint8Array> | undefined;
  const slow = new ReadableStream<Uint8Array>({
    start(controller) {
      late = controller;
    },
  });
  const pending = new Response(slow).json();
  setTimeout(() => late!.enqueue(new TextEncoder().encode('{"a":')), 5);
  setTimeout(() => {
    late!.enqueue(new TextEncoder().encode("1}"));
    late!.close();
  }, 10);
  console.log(JSON.stringify(await pending));
}

main();
