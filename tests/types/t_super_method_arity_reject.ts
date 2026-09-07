// tsc-rejects: TS2554
class Base { step(value: number): number { return value; } }
class Derived extends Base { invalid(): number { return super.step(); } }
