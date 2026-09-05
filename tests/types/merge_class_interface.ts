// A class and an interface of the same name are one thing with the members of
// both. The interface's properties are the class's, laid out where the class's
// own are and promising nothing about who writes them, which is what `x!: T`
// already means here.
class Point {
  x = 1;
}
interface Point {
  y: number;
  label?: string;
}

const p = new Point();
p.y = 5;
console.log(p.x, p.y, p.label);

function move(q: Point): number {
  return q.x + q.y;
}
console.log(move(p));
