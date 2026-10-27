// A value handed in through one interface and read through a wider one: the
// members the wider view names are the object's, whichever the narrower view
// named. An object literal, a record made of one asserted to `object`, a
// class instance, and a value with none of the extra member.
interface Narrow {
  x?: number;
}
interface Wide extends Narrow {
  y?: number;
  label?: string;
}

function extra(n?: Narrow): string {
  const w = n as Wide | undefined;
  return `${w?.x} ${w?.y} ${w?.label}`;
}

class Point {
  x = 3;
  y = 4;
  label = "point";
}

const literal = { x: 1, y: 2, label: "literal" };
console.log(extra(literal));
console.log(extra({ x: 5, y: 6 } as object));
console.log(extra(new Point()));
console.log(extra({ x: 7 }));
console.log(extra(undefined));
