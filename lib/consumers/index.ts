// `node:stream/consumers`: a stream drained into the value it holds.
//
// TypeScript here rather than a table, for the reason `lib/test/` is: a drain
// is a `for await` over the stream and a concatenation, which is a data
// structure and not a syscall. A table entry would have been a call boundary
// around a loop the compiler can already see through, and the drain would have
// had to be written in C for a `ReadableStream` whose `pull` calls back into
// compiled code, which is a coroutine the runtime cannot spell.
//
// **The chunk is bytes.** Node's six take a stream of strings too and
// concatenate those instead, and one body cannot serve both here: the arm for
// the chunk type this instantiation is not gets type-checked all the same, and
// `typeof c === "string"` does not narrow the other one to the empty type. So
// a stream of strings is a compile error naming the bound rather than a
// `Uint8Array` built out of something that was never bytes. A program that has
// one writes the four-line loop itself.
//
// The parameter is a bound and not an annotation, and that is the whole of why
// this compiles: a `Readable` and a `ReadableStream` are both `AsyncIterable`
// to `tsc` and neither is *assignable* to one here, a slot declared that way
// being released through an async generator's destructor. A bound has no slot,
// the body being compiled for the type that arrives, so `satisfies_bound` says
// yes where assignment says no.

/// Every chunk, concatenated. The lengths are added first so the result is one
/// allocation rather than one per chunk.
async function collect<S extends AsyncIterable<Uint8Array>>(
  stream: S,
): Promise<Uint8Array> {
  const parts: Uint8Array[] = [];
  let total = 0;
  for await (const chunk of stream) {
    parts.push(chunk);
    total += chunk.length;
  }
  const out = new Uint8Array(total);
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}

/// The whole stream as UTF-8 text.
export async function text<S extends AsyncIterable<Uint8Array>>(
  stream: S,
): Promise<string> {
  return new TextDecoder().decode(await collect(stream));
}

/// The same, parsed. `unknown` rather than node's `any`, which is the same
/// value said honestly: what comes back is narrowed by `typeof` or by
/// `Array.isArray` before it is used.
export async function json<S extends AsyncIterable<Uint8Array>>(
  stream: S,
): Promise<unknown> {
  return JSON.parse(await text(stream));
}

/// The bytes themselves.
export async function bytes<S extends AsyncIterable<Uint8Array>>(
  stream: S,
): Promise<Uint8Array> {
  return await collect(stream);
}

/// The same bytes as node's `Buffer`, which is what its own `buffer` answers.
export async function buffer<S extends AsyncIterable<Uint8Array>>(
  stream: S,
): Promise<Buffer> {
  return Buffer.from(await collect(stream));
}

/// The storage under them, with nothing said about how to read it.
export async function arrayBuffer<S extends AsyncIterable<Uint8Array>>(
  stream: S,
): Promise<ArrayBuffer> {
  const all = await collect(stream);
  return all.buffer as ArrayBuffer;
}

/// The bytes as a `Blob`, which is what a program hands to `fetch` or writes
/// out again.
export async function blob<S extends AsyncIterable<Uint8Array>>(
  stream: S,
): Promise<Blob> {
  return new Blob([await collect(stream)]);
}
