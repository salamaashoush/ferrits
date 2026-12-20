// A stream walked through an `AsyncIterable`, every turn.
//
//   ./target/release/ferrits --stats tests/leaks/stream_as_async_iterable.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// The walk is an async generator with no body of its own, holding the stream
// it steps. It lets go of the stream when it is let go of, read to the end
// or left part way.
const N = Number(process.argv[2] ?? "500");

function stream(sizes: number[]): ReadableStream<Uint8Array> {
  return new ReadableStream<Uint8Array>({
    start(controller) {
      for (const size of sizes) controller.enqueue(new Uint8Array(size));
      controller.close();
    },
  });
}

async function total(source: AsyncIterable<Uint8Array>, stop: number): Promise<number> {
  let bytes = 0;
  for await (const chunk of source) {
    bytes += chunk.length;
    if (bytes >= stop) break;
  }
  return bytes;
}

let seen = 0;
for (let i = 0; i < N; i++) {
  seen += await total(stream([3, 5, 7]), 100);
  seen += await total(stream([3, 5, 7]), 4);
  const either: AsyncIterable<Uint8Array> | ReadableStream<Uint8Array> = stream([1]);
  seen += await total(either as AsyncIterable<Uint8Array>, 100);
}
console.log("seen " + seen);
