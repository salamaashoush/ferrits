// A destructured name holds what it was given, at the width it was given it.
//
// A `number` here is an `i64` where nothing forced a fraction on it and a
// `double` where something did, and which one is a fixpoint over the program
// rather than a property of the type. A binding the fixpoint does not reach
// keeps the default, and the default is the integer: reading a fraction into
// one truncates, which is a wrong answer rather than a slow one and is not
// something any test with whole numbers in it can see.
//
// Two arms of that fixpoint were missing and each was found the same way.
// `const { x, y } = v` over an object was the first. `const [a, b] = pair()`
// over a tuple was the second, and it hid behind the case that works: the same
// tuple bound whole and read by position was always right, so `t[0]` answered
// `1.5` where `const [a] = t` answered `1`.
//
// Every line here is a fraction on purpose.
function pair(): [number, number] {
  return [1.5, 2.25];
}

const [a, b] = pair();
console.log("call " + a + " " + b);

const t = pair();
const [c, d] = t;
console.log("binding " + c + " " + d + " and by position " + t[0] + " " + t[1]);

const [e, f] = [3.5, 4.25];
console.log("literal " + e + " " + f);

// From an array rather than a tuple, where every element is one width.
const xs = [0.5, 1.5, 2.5];
const [g, h] = xs;
console.log("array " + g + " " + h);

// An integer array stays integral, which is the half of this that must not
// change: demoting everything would be right and slow.
const ints = [1, 2, 3];
const [k, l] = ints;
console.log("ints " + k + " " + l + " " + (k! + l!));

// Nested, and with a rest. The rest binds an array and has no width of its
// own to get wrong.
const [m, [n, o]] = [8.5, [9.25, 10.125]] as [number, [number, number]];
console.log("nested " + m + " " + n + " " + o);

const [p, ...rest] = [11.5, 12.25, 13.125];
console.log("rest " + p + " " + rest.join(","));

// Through a for-of, which binds the same way.
let sum = 0;
for (const [q, r] of [[1.5, 2.5], [3.5, 4.5]] as [number, number][]) {
  sum += q * r;
}
console.log("loop " + sum);
