// `JSON.stringify` of an object whose state is internal slots, with no own
// enumerable property and no `toJSON`, is `{}`: a buffer, a view over one and
// a blob. A typed array writes its indices, and a value of the
// `ArrayBufferView` view is written as whichever of those it holds.

const doc = { d: new ArrayBuffer(2), s: new SharedArrayBuffer(4), v: new DataView(new ArrayBuffer(1)), t: new Uint8Array([1, 2]), b: new Blob(["x"]) };
console.log(JSON.stringify(doc));
console.log(JSON.stringify([new ArrayBuffer(1)]), JSON.stringify(new DataView(new ArrayBuffer(3))));
function show(x: ArrayBuffer | ArrayBufferView): string { return JSON.stringify({ x }); }
console.log(show(new ArrayBuffer(2)), show(new Uint8Array([7])), show(new DataView(new ArrayBuffer(1))));
