// A parameter declared over a generic class, read off the instantiation the
// argument turned out to be. `Box<number>` is a class of its own with a name
// of its own, so `unbox(b: Box<A>)` had nothing in the value to read `A` from
// and said "cannot tell what `A` is". `shape_origin` already answered this for
// an interface; `class_origin` is the same reverse of interning for a class.
class Box<T> {
  constructor(readonly value: T) {}
}

function unbox<A>(b: Box<A>): A {
  return b.value;
}

const unboxArrow = <A>(b: Box<A>): A => b.value;

console.log(unbox(new Box(41)) + 1);
console.log(unbox(new Box("hi")).toUpperCase());
console.log(unboxArrow(new Box(true)));
