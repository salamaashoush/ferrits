// tsc-rejects: TS2741
interface Constructor {
  new (value: number): { value: number };
  label: string;
}
class Plain { constructor(public value: number) {} }
const ctor: Constructor = Plain;
console.log(new ctor(1).value);
