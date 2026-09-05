// `DataView`: the same bytes, read at a width the caller names.
//
// It is the same runtime object a typed array is, a view with a one-byte
// element and an owner, so the counting, the buffer's view list and the
// refresh on a resize are all the ones that already existed. Only the surface
// differs, which is the split `Socket` and `Listener` already are.
//
// Three things separate an access here from an indexed read of a typed array,
// and each is a place to get it wrong. The offset is in bytes and need not be
// aligned. The byte order is the caller's to name and defaults to big-endian,
// which is the one default in this whole surface that is not the machine's.
// And an offset outside the view is a `RangeError` rather than `undefined`:
// this refuses where a subscript clamps.

const b = new ArrayBuffer(16);
const dv = new DataView(b);
console.log("props ", dv.byteLength, dv.byteOffset, dv.buffer.byteLength);

// The default order, and the same bytes read one at a time to show which it
// is: -2 big-endian is ff ff ff fe, so the first byte is the sign end.
dv.setInt32(0, -2);
console.log("be    ", dv.getInt32(0), dv.getUint32(0), dv.getInt8(0), dv.getUint8(3));

// The same value the other way round, where the low byte comes first.
dv.setInt32(4, -2, true);
console.log("le    ", dv.getInt32(4, true), dv.getUint8(4), dv.getUint8(7));
console.log("cross ", dv.getInt32(4), dv.getUint32(0, true));

// Signedness is the accessor's, not the bytes'.
dv.setUint16(8, 65535);
console.log("signed", dv.getUint16(8), dv.getInt16(8));

// A store is `ToIntN` at the accessor's width, the same wrapping a typed
// array's store performs.
dv.setUint16(10, 70000);
console.log("wrap  ", dv.getUint16(10), dv.getInt16(10));
dv.setInt8(12, 300);
console.log("wrap8 ", dv.getInt8(12), dv.getUint8(12));

// The float widths, which are a reinterpretation rather than a conversion, so
// a `Float32Array`'s rounding is what `setFloat32` does too.
dv.setFloat64(0, 0.1, true);
console.log("f64   ", dv.getFloat64(0, true));
dv.setFloat32(0, 0.1, true);
console.log("f32   ", dv.getFloat32(0, true));

// Unaligned, which a typed array cannot be and this is required to allow.
dv.setInt32(1, 0x01020304);
console.log("odd   ", dv.getInt32(1), dv.getUint8(1), dv.getUint8(4));

// The bytes belong to the buffer, so everything written here is visible
// through a typed array over the same buffer and the other way round.
const u8 = new Uint8Array(b);
dv.setUint8(15, 0xab);
u8[14] = 0xcd;
console.log("shared", u8[15], dv.getUint8(14), dv.getUint16(14));

// A window of the buffer, whose own offsets start at zero again.
const window = new DataView(b, 8, 4);
window.setUint8(0, 0x11);
console.log("window", window.byteLength, window.byteOffset, dv.getUint8(8));

// Refusing rather than clamping, at both ends and for a width that runs off
// the end of a view that starts inside it.
try {
  dv.getInt32(14);
  console.log("past  ", "no throw");
} catch {
  console.log("past  ", "threw");
}
try {
  dv.getInt32(-1);
  console.log("before", "no throw");
} catch {
  console.log("before", "threw");
}
try {
  window.getInt32(2);
  console.log("window oob", "no throw");
} catch {
  console.log("window oob", "threw");
}
