// tsc-rejects: TS2694
declare namespace Types { type Wrap<T> = { value: T }; }
declare namespace Outer {
  namespace Types {}
  type Invalid = Types.Wrap<number>;
}
const invalid: Outer.Invalid = 1;
console.log(invalid);
