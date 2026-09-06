// tsc-rejects: TS2345
function size(buffer: ArrayBufferLike): number {
  return buffer.byteLength;
}
console.log(size(new Uint8Array(4)));
