// A regexp literal is one of two things here, and which one it is decides
// what it can do.
//
// A pattern with no annotation is compiled where it is written: the matcher is
// a function the emitter wrote, and there is no object at run time to call a
// method on. That is what makes `test` a direct call rather than a walk of
// someone else's instructions. What it cannot do is keep state, and `g` and
// `y` are exactly the two flags that need some: both read `lastIndex` and both
// write it back, which is how a subject is walked one match at a time. So a
// name bound to a pattern carrying either is the object instead, and the rest
// stay compiled.
//
// Before that, `const e = /x/g; e.exec(s)` answered the first match forever,
// which a `while` loop over the matches turns into a program that does not
// stop. Nothing said so.

const stateless = /ab+c/i;
const stateful = /a(\d)/g;

// The accessors of a compiled pattern are constants: the pattern and its flags
// are both known where it is written. They used to read as members that did
// not exist, the two types printing the same and only the object having a
// surface.
console.log("compiled", stateless.source, stateless.flags, stateless.lastIndex);
console.log("flags   ", stateless.global, stateless.ignoreCase, stateless.multiline);
console.log("more    ", stateless.dotAll, stateless.sticky, stateless.unicode, stateless.hasIndices);

// The flags come back in the specification's order rather than the order they
// were written in.
console.log("order   ", /a/im.flags, /a/mi.flags);

// The object answers the same questions, and keeps `lastIndex` between calls.
console.log("object  ", stateful.source, stateful.flags, stateful.lastIndex);
console.log("walk    ", stateful.test("a1 a2"), stateful.lastIndex);
console.log("walk    ", stateful.test("a1 a2"), stateful.lastIndex);
console.log("walk    ", stateful.test("a1 a2"), stateful.lastIndex);

// The classic loop, which needs `lastIndex` to move or it never ends.
const pairs = /a(\d)/g;
const found: string[] = [];
let m = pairs.exec("a1 a2 a3");
while (m !== null) {
  found.push(m[1] as string);
  m = pairs.exec("a1 a2 a3");
}
console.log("loop    ", found.join(","));

// Both print as the pattern written back out, at the top level and inside a
// container, and both convert to a string the same way.
console.log("print   ", stateless, stateful);
console.log("string  ", String(stateless), String(stateful), stateful.toString());
console.log("nested  ", [stateful, /z/]);

// A pattern used where it is written is a fresh object in node too, so its
// `lastIndex` is always zero and it stays compiled here.
console.log("inline  ", /a(\d)/g.test("a1"), /a(\d)/g.test("a1"));

// The two names `tsc` gives what `match` and `exec` answer, both of which a
// program has to be able to write in an annotation: a `while` loop over `exec`
// declares its variable, and one that could not name the type could not be
// written at all.
const pattern = /(\d+)-(\w+)/g;
const subject = "12-ab 34-cd";
let hit: RegExpExecArray | null = pattern.exec(subject);
while (hit !== null) {
  console.log(hit[0], hit[1], hit[2], hit.index);
  hit = pattern.exec(subject);
}
const once: RegExpMatchArray | null = subject.match(/(\w+)-(\w+)/);
console.log(once === null ? "none" : once[1] + "/" + once[2]);
