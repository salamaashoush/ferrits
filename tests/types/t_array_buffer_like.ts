function size(buffer: ArrayBufferLike): number {
  if (buffer instanceof SharedArrayBuffer) {
    return buffer.byteLength;
  }
  return buffer.byteLength;
}

function create(shared: boolean): ArrayBufferLike {
  if (shared) return new SharedArrayBuffer(12);
  return new ArrayBuffer(8);
}

// The platform alias and its explicit union must have identical types.
function explicit(buffer: ArrayBuffer | SharedArrayBuffer): ArrayBufferLike {
  return buffer;
}

function commonSize(buffer: ArrayBufferLike): number {
  return buffer.byteLength;
}

console.log(size(create(false)), size(create(true)));
console.log(size(explicit(new ArrayBuffer(3))));
const buffers: ArrayBufferLike[] = [create(false), create(true)];
for (const buffer of buffers) console.log(size(buffer), commonSize(buffer));
