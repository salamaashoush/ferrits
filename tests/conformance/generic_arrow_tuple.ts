// A generic arrow in a field answering a tuple of its type parameters: each
// call's instance builds the tuple at that call's types, and one read as a
// value or stored over the field answers at the bounds and is read into the
// call's tuple.
class Box {
  twice = <T>(x: T): [T, T] => [x, x];
  pair = <A, B>(a: A, b: B): [A, B] => [a, b];
}
const b = new Box();
console.log(b.twice(1), b.twice("salama"), b.pair("ashoush", 2));
const t = b.twice(3);
t[0] = 4;
console.log(t[0] + t[1]);
const f = b.twice;
console.log(f(5));
const g = b.pair;
console.log(b.pair(true, null), g(1, "x"));

class Tagger {
  tag = "salama";
  label = <T>(x: T): [string, T] => [this.tag, x];
}
const tagger = new Tagger();
console.log(tagger.label(1), tagger.label("ashoush"));
const read = tagger.label;
console.log(read(true));
tagger.label = <T>(x: T): [string, T] => ["over", x];
console.log(tagger.label(2));
