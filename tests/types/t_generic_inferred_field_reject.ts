// tsc-rejects: TS2345
class InferredList<T> { values = new Array<T>(); }
class Strings extends InferredList<string> {}
const value = new Strings();
value.values.push(42);
export {};
