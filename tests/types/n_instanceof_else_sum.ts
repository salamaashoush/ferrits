// `x instanceof C` failing rules `C` out of a union that also holds layouts,
// which is what an early return after the test leaves the rest of a body
// with: the buffer overload of a constructor that takes a frame or bytes.
type Bytes = ArrayBuffer | SharedArrayBuffer | ArrayBufferView;

class Frame {
  readonly size: number;
  constructor(size: number) { this.size = size; }
}

function size(source: Bytes): number {
  return source.byteLength;
}

function measure(from: Frame | Bytes): number {
  if (from instanceof Frame) {
    return from.size;
  }
  return size(from);
}

function either(from: Frame | Bytes): string {
  if (from instanceof Frame) return `frame ${from.size}`;
  else return `bytes ${size(from)}`;
}

console.log(measure(new Frame(4)), measure(new Uint8Array(3)), measure(new ArrayBuffer(5)));
console.log(either(new Frame(9)), either(new Float64Array(2)));
