// A typed array's `from` reads what `Array.from` reads, a string, a set, a
// generator or another typed array, and applies the map where one is written.
const bytes = Uint8Array.from(atob("aGk="), (c) => c.charCodeAt(0));
console.log(bytes, new TextDecoder().decode(bytes));
console.log(Uint8Array.from([1, 2, 3]), Int16Array.from([1, -2], (v, i) => v * 10 + i));
console.log(Float64Array.from(new Set([0.5, 1.5])), Uint32Array.from(new Uint8Array([7, 8])));
function* counts(): Generator<number> {
  yield 4;
  yield 300;
}
console.log(Uint8Array.from(counts()), Uint8ClampedArray.from(counts()));
console.log(Uint8Array.from({ length: 3 }, (_, i) => i * i));
