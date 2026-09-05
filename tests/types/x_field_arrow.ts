// A class property holding an arrow, which is how TypeScript writes a method
// that keeps its receiver. The field needed an annotation repeating what the
// arrow already says, because the declaration pass reads a literal initialiser
// and nothing else; a function that annotates every parameter and its result
// is not an arbitrary initialiser, it is a signature in the other syntax.

class Counter {
  n: number = 0;

  bump = (by: number): number => {
    this.n += by;
    return this.n;
  };

  // A default and an optional, which are the two things that make the ABI
  // differ from the annotation: the caller pads the slot and the body tests it.
  add = (a: number, b: number = 10, c?: number): number => a + b + (c ?? 0);

  read = (): number => this.n;

  later = async (): Promise<number> => this.n * 2;

  // A function expression rather than an arrow, which has the same three
  // things written in the same three places.
  shout = function (s: string): string {
    return s.toUpperCase();
  };

  // A literal still reads as one.
  label = "counter";
}

async function main(): Promise<void> {
  const c = new Counter();
  console.log(c.bump(2), c.bump(3), c.read());
  console.log(c.add(1), c.add(1, 2), c.add(1, 2, 3));
  console.log(c.shout("hi"), c.label);
  console.log(await c.later());
}

main();
