// `Array.prototype.map.call(source, f)` is a new array of what `f` answers
// for each element, as `Array.from(source, f)` is.
const bytes = new Uint8Array([1, 15, 255]);
const hex = Array.prototype.map.call(bytes, (x) => ("00" + x.toString(16)).slice(-2)).join("");
console.log(hex);
console.log(Array.prototype.map.call("abc", (c, i) => c + i));
export {};
