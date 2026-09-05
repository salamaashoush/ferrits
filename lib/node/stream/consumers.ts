// `node:stream/consumers`: a stream drained into the value it holds.
//
// TypeScript here rather than a table, for the reason `lib/node/test/` is: a drain
// is a `for await` over the stream and a concatenation, which is a data
// structure and not a syscall. A table entry would have been a call boundary
// around a loop the compiler can already see through, and the drain would have
// had to be written in C for a `ReadableStream` whose `pull` calls back into
// compiled code, which is a coroutine the runtime cannot spell.
//
// **The chunk is a string or bytes**, which is what node's six take. One body
// serves both because the chunk is widened into a union before it is asked
// about: the bound is what an instantiation *may* hand over and the chunk's
// own type is what it *did*, so `typeof c === "string"` over the concrete one
// is a redundant test whose other arm gets type-checked all the same. Widening
// costs a tag in the low bits of the pointer and no allocation, and it turns
// the dead arm into a live one.
//
// The parameter is a bound and not an annotation, and that is the whole of why
// this compiles: a `Readable` and a `ReadableStream` are both `AsyncIterable`
// to `tsc` and neither is *assignable* to one here, a slot declared that way
// being released through an async generator's destructor. A bound has no slot,
// the body being compiled for the type that arrives, so `satisfies_bound` says
// yes where assignment says no, and it is covariant in the element for the
// same reason.

/// A chunk is a string or bytes, and it arrives as whichever one the stream
/// holds. This is the widening: the type says both where the value is one.
type Chunk = string | Uint8Array;

/// Every chunk, concatenated, with a string encoded as the UTF-8 node's
/// `Buffer.from(chunk)` makes of it. The lengths are added first so the result
/// is one allocation rather than one per chunk.
async function collect<S extends AsyncIterable<Chunk>>(
  stream: S,
): Promise<Uint8Array> {
  const enc = new TextEncoder();
  const parts: Uint8Array[] = [];
  let total = 0;
  for await (const chunk of stream) {
    const c: Chunk = chunk;
    const part = typeof c === "string" ? enc.encode(c) : c;
    parts.push(part);
    total += part.length;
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
///
/// A string chunk is concatenated rather than encoded and decoded again, which
/// is node's own order and is what keeps a lone surrogate one: `Buffer.from`
/// would answer U+FFFD for it. The decoder is a streaming one, so bytes that
/// end mid-character wait for the chunk carrying the rest, and the flush at
/// the end is what turns a sequence whose rest never came into U+FFFD.
export async function text<S extends AsyncIterable<Chunk>>(
  stream: S,
): Promise<string> {
  const dec = new TextDecoder();
  let out = "";
  for await (const chunk of stream) {
    const c: Chunk = chunk;
    out += typeof c === "string" ? c : dec.decode(c, { stream: true });
  }
  return out + dec.decode();
}

/// The same, parsed. `unknown` rather than node's `any`, which is the same
/// value said honestly: what comes back is narrowed by `typeof` or by
/// `Array.isArray` before it is used.
export async function json<S extends AsyncIterable<Chunk>>(
  stream: S,
): Promise<unknown> {
  return JSON.parse(await text(stream));
}

/// The bytes themselves.
export async function bytes<S extends AsyncIterable<Chunk>>(
  stream: S,
): Promise<Uint8Array> {
  return await collect(stream);
}

/// The same bytes as node's `Buffer`, which is what its own `buffer` answers.
export async function buffer<S extends AsyncIterable<Chunk>>(
  stream: S,
): Promise<Buffer> {
  return Buffer.from(await collect(stream));
}

/// The storage under them, with nothing said about how to read it.
export async function arrayBuffer<S extends AsyncIterable<Chunk>>(
  stream: S,
): Promise<ArrayBuffer> {
  const all = await collect(stream);
  return all.buffer as ArrayBuffer;
}

/// The bytes as a `Blob`, which is what a program hands to `fetch` or writes
/// out again.
export async function blob<S extends AsyncIterable<Chunk>>(
  stream: S,
): Promise<Blob> {
  return new Blob([await collect(stream)]);
}
