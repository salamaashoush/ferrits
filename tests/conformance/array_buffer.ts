// `ArrayBuffer`, and the views that read it.
//
// The buffer owns the bytes and every view holds a counted reference to it,
// which is the same shape a string slice has had here since before typed
// arrays did: the slice keeps the string alive and reads into it rather than
// copying.
//
// What is new is that the bytes move. `resize` changes the length and
// `transfer` takes them away, and a view has already cached where they were,
// because caching is what keeps `a[i]` one load and a GEP rather than a chase
// through the buffer on every element. So the buffer patches the views: it
// holds the live ones and rewrites their pointer and length itself, which puts
// the whole cost on `resize`, and `resize` is rare where an element read is
// not.
//
// Two views of different widths over one buffer are the same bytes read two
// ways, and that is what the alias sets in `emit.rs` had to stop denying. They
// were keyed on the payload's type, so a `Uint8Array` and a `Uint32Array` were
// told they could not overlap; every access through a view now shares one set
// instead. The `alias` lines below are what that is for, and without the
// change they are free to answer whatever the optimiser found convenient.

const buf = new ArrayBuffer(16);
console.log("buffer  ", buf.byteLength, buf.resizable, buf.detached, buf.maxByteLength);

const u8 = new Uint8Array(buf);
const u32 = new Uint32Array(buf);
console.log("lengths ", u8.length, u32.length);
console.log("bytes   ", u8.byteOffset, u8.byteLength, u32.byteOffset, u32.byteLength);
console.log("perElem ", u8.BYTES_PER_ELEMENT, u32.BYTES_PER_ELEMENT);

// One write, read back at the other width. The order is the machine's, which
// is what node answers too rather than a byte order of its own.
u32[0] = 0x01020304;
console.log("alias   ", u8[0], u8[1], u8[2], u8[3]);
u8[0] = 0xff;
console.log("back    ", u32[0]);

// A view with an offset and a length, which reads a window of the same bytes.
const window = new Uint8Array(buf, 4, 4);
window[0] = 9;
console.log("window  ", window.length, window.byteOffset, u8[4]);

// `subarray` is the other end of the pair `slice` is: one shares and one
// copies, and only the first has an aliasing question.
const shared = u8.subarray(8, 12);
const copied = u8.slice(8, 12);
shared[0] = 7;
copied[1] = 6;
console.log("subarray", shared.length, shared.byteOffset, u8[8]);
console.log("slice   ", copied.length, u8[9]);

console.log("isView  ", ArrayBuffer.isView(u8), buf.slice(0, 4).byteLength);
console.log("buffer  ", u8.buffer.byteLength, window.buffer.byteLength);

// A typed array made from a length owns its payload, and asking for `.buffer`
// is what gives it one. That the two then share is observable.
const owned = new Uint8Array(4);
const adopted = new Uint32Array(owned.buffer);
adopted[0] = 0x0a0b0c0d;
console.log("adopted ", owned[0], owned[3], owned.buffer.byteLength);

// The resizable half. A view made without a length tracks the buffer and one
// made with a length does not, and the two answer differently at every step.
const grow = new ArrayBuffer(8, { maxByteLength: 16 });
console.log("grow    ", grow.byteLength, grow.maxByteLength, grow.resizable);

const tracking = new Uint8Array(grow);
const fixed = new Uint8Array(grow, 0, 8);
tracking[0] = 1;
console.log("before  ", tracking.length, fixed.length);

grow.resize(16);
console.log("grown   ", grow.byteLength, tracking.length, fixed.length, tracking[0]);

// Shrinking past a fixed-length view's end puts it out of bounds, which reads
// as a length of zero, and growing back past it brings it back.
grow.resize(4);
console.log("shrunk  ", grow.byteLength, tracking.length, fixed.length, tracking[0]);
grow.resize(12);
console.log("regrown ", grow.byteLength, tracking.length, fixed.length);

// Detaching. Every view goes to zero, so a read is `undefined` and a write is
// dropped, which is what a length of zero already produces: there is no test
// for it anywhere on the element path.
const moved = grow.transfer();
console.log("detached", grow.detached, grow.byteLength, tracking.length);
console.log("moved   ", moved.byteLength, moved.resizable, moved.maxByteLength);
console.log("read    ", tracking[0]);
tracking[0] = 5;
console.log("write   ", tracking[0], tracking.length);

// The two refusals, which are `TypeError`s in node rather than no-ops.
try {
  grow.resize(4);
  console.log("detached resize", "no throw");
} catch {
  console.log("detached resize", "threw");
}
const fixedBuf = new ArrayBuffer(4);
try {
  fixedBuf.resize(2);
  console.log("fixed resize   ", "no throw");
} catch {
  console.log("fixed resize   ", "threw");
}

// An offset that does not divide the width is a `RangeError`, and so is a
// length that runs past the end.
try {
  new Uint32Array(buf, 2);
  console.log("bad offset     ", "no throw");
} catch {
  console.log("bad offset     ", "threw");
}
try {
  new Uint8Array(buf, 0, 99);
  console.log("bad length     ", "no throw");
} catch {
  console.log("bad length     ", "threw");
}
