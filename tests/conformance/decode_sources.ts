// `TextDecoder.decode` takes any buffer source: a buffer, a view of one or
// a range of one, and reads only the bytes it covers.
const bytes = new TextEncoder().encode("salama ashoush");
const d = new TextDecoder("utf-8");
console.log(d.decode(bytes));
console.log(d.decode(bytes.buffer));
console.log(d.decode(new DataView(bytes.buffer, 7, 7)));
console.log(d.decode(bytes.subarray(0, 6)));
console.log(d.decode(new Uint16Array(bytes.buffer.slice(0, 6))));
console.log(JSON.stringify(d.decode()));
const either: ArrayBuffer | Uint8Array = Math.random() > 2 ? bytes : bytes.buffer;
console.log(d.decode(either));
export const bufferToString = (buffer: ArrayBuffer): string => {
  if (buffer instanceof ArrayBuffer) {
    return new TextDecoder("utf-8").decode(buffer);
  }
  return buffer;
};
console.log(bufferToString(bytes.buffer));
