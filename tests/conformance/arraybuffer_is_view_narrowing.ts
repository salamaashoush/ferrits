import { strictEqual } from "node:assert";

function describe(data: ArrayBuffer | SharedArrayBuffer | ArrayBufferView): string {
  if (data instanceof ArrayBuffer) return "array:" + data.byteLength;
  if (data instanceof SharedArrayBuffer) return "shared:" + data.byteLength;
  if (!ArrayBuffer.isView(data)) return "not-view";
  if (data instanceof Uint8Array) return "bytes:" + data.byteOffset + ":" + data.byteLength;
  if (data instanceof DataView) return "data:" + data.byteOffset + ":" + data.byteLength;
  return "view:" + data.byteOffset + ":" + data.byteLength;
}

function union(data: Uint16Array | DataView | string | null): string {
  if (ArrayBuffer.isView(data)) {
    if (data instanceof DataView) return "data:" + data.getUint8(0);
    return "words:" + data.length + ":" + data[0];
  }
  return data === null ? "null" : data.toUpperCase();
}

function excluded(data: Uint8Array | DataView | string): string {
  if (!ArrayBuffer.isView(data)) return data.toUpperCase();
  return "view:" + data.byteLength;
}

function structuralUnion(data: ArrayBufferView | string | null): number {
  if (ArrayBuffer.isView(data)) return data.byteLength;
  return typeof data === "string" ? data.length : -1;
}

function brand(data: ArrayBufferView | string): string {
  if (data instanceof Uint8Array) return "bytes:" + data.length;
  if (data instanceof DataView) return "data:" + data.byteLength;
  return "other";
}

function shadow(ArrayBuffer: { isView(value: string | number): boolean }, value: string | number): string {
  if (ArrayBuffer.isView(value)) return typeof value;
  return "false";
}

const bytes = new ArrayBuffer(16);
const words = new Uint16Array(bytes, 4, 2);
words[0] = 7;
const data = new DataView(bytes, 1, 3);
data.setUint8(0, 9);
const shared = new SharedArrayBuffer(12);
const structural: ArrayBufferView = { buffer: bytes, byteLength: 16, byteOffset: 0 };
strictEqual(describe(bytes), "array:16");
strictEqual(describe(shared), "shared:12");
strictEqual(describe(new Uint8Array(bytes, 2, 3)), "bytes:2:3");
strictEqual(describe(new Uint8Array(shared, 3, 4)), "bytes:3:4");
strictEqual(describe(data), "data:1:3");
strictEqual(describe(words), "view:4:4");
strictEqual(describe(structural), "not-view");
strictEqual(union(words), "words:2:7");
strictEqual(union(data), "data:9");
strictEqual(union("Salama"), "SALAMA");
strictEqual(union(null), "null");
strictEqual(excluded("Salama"), "SALAMA");
strictEqual(excluded(new Uint8Array(3)), "view:3");
strictEqual(excluded(data), "view:3");
strictEqual(structuralUnion(new Uint8Array(5)), 5);
strictEqual(structuralUnion(new DataView(bytes)), 16);
strictEqual(structuralUnion(structural), -1);
strictEqual(structuralUnion("Salama"), 6);
strictEqual(structuralUnion(null), -1);
strictEqual(brand(new Uint8Array(5)), "bytes:5");
strictEqual(brand(data), "data:3");
strictEqual(brand(structural), "other");
strictEqual(brand("Salama"), "other");
strictEqual(shadow({ isView: () => true }, 7), "number");
console.log("ArrayBuffer.isView narrowing: ok");
