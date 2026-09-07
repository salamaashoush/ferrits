// tsc-rejects: TS2344
class Base { protected hidden: number = 1; }
class Derived extends Base { visible: number = 2; }
type Hidden = Pick<Derived, "hidden">;
const value: Hidden = { hidden: 3 };
console.log(value);
export {};
