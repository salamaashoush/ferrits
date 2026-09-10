// tsc-rejects: TS2344
type BadView = ArrayBufferView<number>;
const view: BadView = { buffer: 1, byteLength: 0, byteOffset: 0 };
console.log(view);
