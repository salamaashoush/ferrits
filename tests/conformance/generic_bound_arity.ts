// A call through a value declared as a type parameter is checked against the
// bound, which is what `tsc` checks it against: a class whose constructor
// takes nothing satisfies `new (o: number) => T`, and is handed the argument
// anyway, which still runs.
interface Maker {
  new (o: number): { v: number };
}

class A {
  v = 7;
}

class B {
  v: number;
  constructor(o: number) {
    this.v = o * 2;
  }
}

function make<C extends Maker>(c: C): number {
  return new c(3).v;
}
console.log(make(A), make(B));

let ran = 0;
function call<F extends (x: number, y: string) => void>(f: F): void {
  f(++ran, `run ${ran}`);
}
call(() => console.log("no parameters"));
call((x: number) => console.log("one", x));
console.log("arguments ran", ran);
