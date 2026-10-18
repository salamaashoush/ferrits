// `splice` as a statement releases what it takes out where it lies, and as
// an expression answers it: both over numbers, strings, objects and a union.
const a = [1, 2, 3, 4, 5];
a.splice(1, 2);
console.log(a);
const s = ["x", "y", "z", "w"];
s.splice(1, 0, "ins");
s.splice(2, 1);
s.splice(-1);
console.log(s, s.splice(0, 1), s);
const objs = [{ n: 1 }, { n: 2 }, { n: 3 }];
objs.splice(0, 2, { n: 9 });
console.log(objs);
const u: (string | number)[] = [1, "a", 2, "b"];
u.splice(1, 2);
console.log(u);
