// tsc-rejects: TS2322
interface RequiredCallback { call: (n: number) => number }
class OptionalCallback { call?: (n: number) => number; }
const required: RequiredCallback = new OptionalCallback();
console.log(required.call(1));
