// A stream where an `AsyncIterable` is wanted, which a stream is: handed to
// a function that takes one, held in a name declared one, and asserted to be
// one out of a union with a generator. `Symbol.asyncIterator in x` is
// answered from the type of `x`, as `Symbol.iterator in x` is.
async function total(source: AsyncIterable<Uint8Array>): Promise<string> {
  let bytes = 0;
  let chunks = 0;
  for await (const chunk of source) {
    bytes += chunk.length;
    chunks++;
  }
  return `${chunks} chunks ${bytes} bytes`;
}

function stream(sizes: number[]): ReadableStream<Uint8Array> {
  return new ReadableStream<Uint8Array>({
    start(controller) {
      for (const size of sizes) controller.enqueue(new Uint8Array(size));
      controller.close();
    },
  });
}

async function* made(): AsyncGenerator<Uint8Array> {
  yield new Uint8Array(2);
  yield new Uint8Array(4);
}

console.log(await total(stream([3, 5])));
console.log(await total(made()));
const held: AsyncIterable<Uint8Array> = new Response("twelve bytes").body!;
console.log(await total(held));

// What a program writes for a runtime whose streams are not walked: the test
// is true of both members here, so the stream goes out as the walk over it.
const iterate = <T>(source: AsyncIterable<T> | ReadableStream<T>): AsyncIterable<T> =>
  Symbol.asyncIterator in source ? (source as AsyncIterable<T>) : read(source);

async function* read<T>(source: ReadableStream<T>): AsyncGenerator<T> {
  const reader = source.getReader();
  try {
    for (let step; !(step = await reader.read()).done;) yield step.value;
  } finally {
    reader.releaseLock();
  }
}

for await (const chunk of iterate(made())) console.log("generator", chunk.length);
for await (const chunk of iterate(stream([7, 8]))) console.log("stream", chunk.length);
console.log(
  Symbol.asyncIterator in made(),
  Symbol.iterator in [1],
  Symbol.asyncIterator in [1],
  Symbol.iterator in new Set([1]),
  Symbol.asyncIterator in stream([]),
);

export {};
