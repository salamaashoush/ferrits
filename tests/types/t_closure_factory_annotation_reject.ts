// tsc-rejects: TS2339
// Resolving the initializer early must retain its public constructor view.
interface Public { read(): number; }
interface Factory extends FactoryBase<Public> {}
interface FactoryBase<T> { (): new() => T; }
class Concrete { hidden: number = 99; read(): number { return 7; } }
const factory: Factory = () => Concrete;
class Derived extends factory() {}
console.log(new Derived().read());
console.log(new Derived().hidden);
