class Base { value = 'base'; }
class Derived extends Base { extra = 'derived'; }
function erase(value: Base): unknown { return value; }
function raise(value: Base): void { throw value; }
const value = new Derived();
const erased = erase(value);
console.log(erased instanceof Base, erased instanceof Derived);
try { raise(value); } catch (error) { console.log(error instanceof Base, error instanceof Derived); }
