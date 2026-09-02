// A default is what a parameter has instead of the absence, and the absence
// has to survive the call to be tested for. A lambda carries it in its ABI
// type, which only the contextual hint used to supply; a named function and a
// method carry a count instead. Either way the slot has to be wide enough for
// what the default holds, which is what truncated a fraction to nothing.

const outer = 10;

const plain = (n: number = 5): number => n * 2;
const fraction = (n: number = 0.25): number => n * 4;
const captured = (n: number = outer): number => n + 1;
const two = (s: string = "d", n: number = 1): string => s.repeat(n);
const prior = (x: number, y: number = x + 1): number => x + y;
const marked = (a: number, b?: number): number => a + (b ?? 100);
const later = async (n: number = 3): Promise<number> => n * 2;

function named(n: number = 0.5): number {
  return n * 4;
}

function namedMarked(n?: number): number {
  return n ?? 9;
}

class Holder {
  scale = 2;

  method(n: number = 0.25): number {
    return n * this.scale;
  }

  marked(n?: number): number {
    return n ?? 7;
  }
}

function returnsLambda(): (n?: number) => number {
  return (n: number = 7): number => n * 3;
}

const h = new Holder();

console.log(plain(), plain(3));
console.log(fraction(), fraction(2));
console.log(captured(), captured(1));
console.log(two(), two("x", 3));
console.log(prior(1), prior(1, 9));
console.log(marked(1), marked(1, 2));
console.log(await later(), await later(7));
console.log(named(), named(2));
console.log(namedMarked(), namedMarked(1));
console.log(h.method(), h.method(4));
console.log(h.marked(), h.marked(1));
console.log(returnsLambda()(), returnsLambda()(2));

export {};
