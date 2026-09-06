// tsc-rejects: TS2511
abstract class Base { value = 1; }
function build(C: abstract new() => Base): Base { return new C(); }
console.log(build(Base).value);
