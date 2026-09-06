interface Base { (): number; }
interface Derived extends Base { label?: string; }
const value: Derived = (): number => 9;
console.log(value());

type CallAlias = () => number;
interface AliasDerived extends CallAlias { label?: string; }
const aliased: AliasDerived = (): number => 10;
console.log(aliased());

interface GenericBase<T> { (value: T): T; }
interface GenericDerived<T> extends GenericBase<T> { label?: string; }
const echo: GenericDerived<string> = (value: string): string => value;
console.log(echo("inherited"));

interface Readable { read(): number; }
class Box { read(): number { return 11; } }
interface ConstructorBase { new (): Readable; }
interface Constructor extends ConstructorBase { label?: string; }
const ctor: Constructor = Box;
console.log(new ctor().read());
