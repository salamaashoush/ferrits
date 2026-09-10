import { types } from "node:util";

function inspect(value: unknown): void {
  console.log(ArrayBuffer.isView(value), types.isArrayBufferView(value));
  if (ArrayBuffer.isView(value)) {
    console.log(value.byteOffset, value.byteLength, value.buffer.byteLength);
    console.log(ArrayBuffer.isView(value), value instanceof DataView);
    const erased: unknown = value;
    console.log(erased === value, ArrayBuffer.isView(erased));
    const bytes = new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
    console.log(bytes.length, bytes.buffer === value.buffer);
  }
}

const buffer = new ArrayBuffer(32);
inspect(new Uint8Array(buffer, 3, 5));
inspect(new DataView(buffer, 4, 12));
inspect(new Int8Array(2));
inspect(new Uint8ClampedArray(2));
inspect(new Int16Array(2));
inspect(new Uint16Array(2));
inspect(new Int32Array(2));
inspect(new Uint32Array(2));
inspect(new Float32Array(2));
inspect(new Float16Array(2));
inspect(new Float64Array(2));
inspect(new BigInt64Array(2));
inspect(new BigUint64Array(2));
inspect(buffer);
inspect(null);
inspect(undefined);
inspect(1);
inspect(true);
inspect("sashoush");
inspect([1, 2]);
inspect({ buffer, byteOffset: 3, byteLength: 5 });

function common(value: ArrayBufferView): void {
  console.log(value.byteOffset, value.byteLength, value.buffer === buffer);
  console.log(ArrayBuffer.isView(value), types.isArrayBufferView(value));
  if (ArrayBuffer.isView(value)) {
    console.log(value.byteLength);
  }
}
common(new Uint16Array(buffer, 4, 3));
common(new DataView(buffer, 2, 6));
common({ buffer, byteOffset: 2, byteLength: 6 });

function union(value: Uint8Array | DataView | string): void {
  if (ArrayBuffer.isView(value)) {
    console.log(value.byteLength);
  } else {
    console.log(value.toUpperCase());
  }
}
union(new Uint8Array(3));
union(new DataView(buffer, 0, 6));
union("sashoush");

function optional(value?: Uint8Array): void {
  console.log(ArrayBuffer.isView(value));
}
optional();
optional(new Uint8Array(1));

function optionalUnion(value?: Uint8Array | DataView): void {
  console.log(ArrayBuffer.isView(value), types.isArrayBufferView(value));
}
optionalUnion();
optionalUnion(new Uint8Array(1));
optionalUnion(new DataView(buffer));

let calls = 0;
function next(): unknown {
  calls++;
  return new DataView(buffer);
}
console.log(ArrayBuffer.isView(next()), calls);
console.log(types.isArrayBufferView(next()), calls);

function read(value: unknown): void {
  if (ArrayBuffer.isView(value) && value instanceof DataView) {
    console.log(value.getUint8(0));
  }
}
const view = new DataView(buffer);
view.setUint8(0, 42);
read(view);

function reify(value: ArrayBufferView): void {
  const typed = value as Uint8Array;
  console.log(typed.length, typed[0]);
}
reify(new Uint8Array(buffer));

function maybe(value?: ArrayBufferView): void {
  if (ArrayBuffer.isView(value)) console.log(value.byteLength);
  else console.log("absent");
}
maybe();
maybe(view);

function over(value: ArrayBufferLike): void {
  const bytes = new Uint16Array(value, 2, 3);
  const data = new DataView(value, 2, 6);
  bytes[0] = 7;
  console.log(bytes.byteOffset, data.byteLength, bytes[0]);
}
over(new ArrayBuffer(10));
over(new SharedArrayBuffer(10));
