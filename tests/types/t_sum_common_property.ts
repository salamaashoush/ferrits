function length(value: string | number[] | Uint8Array): number {
  return value.length;
}
function bytes(value: ArrayBuffer | SharedArrayBuffer | DataView | Uint16Array): number {
  return value.byteLength;
}
function field(value: { count: number; left: string } | { count: number; right: boolean }): number {
  return value.count;
}
function mixed(value: { value: string } | { value: number }): string | number {
  return value.value;
}
function optional(value: { value?: string; left: boolean } | { value: number }): string | number | undefined {
  return value.value;
}
console.log(length("abc"), length([1, 2]), length(new Uint8Array(4)));
console.log(bytes(new ArrayBuffer(5)), bytes(new SharedArrayBuffer(6)));
console.log(bytes(new DataView(new ArrayBuffer(7))), bytes(new Uint16Array(4)));
console.log(field({ count: 8, left: "x" }), field({ count: 9, right: true }));
const stringValue = { value: "hello" };
const numberValue = { value: 10 };
console.log(mixed(stringValue), mixed(numberValue));
console.log(optional({ left: true }), optional({ left: false, value: "world" }), optional({ value: 11 }));
