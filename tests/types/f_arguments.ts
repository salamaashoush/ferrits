// `IArguments` is the type `arguments` has, and it is not the array it is held
// as: `tsc` takes neither for the other, so an `unknown[]` cannot be written
// where one is wanted and one cannot be written where an `unknown[]` is.
//
// What a program may ask of it is what the two operations give: its length,
// and an element by index. Both are the array's own, under this name.

function width(args: IArguments): number {
  return args.length;
}

function firstOf(args: IArguments): unknown {
  return args[0];
}

const f = function (a: string, b: string): string {
  return width(arguments) + ":" + String(firstOf(arguments));
};
console.log(f("x", "y"));

// An arrow has no `arguments` of its own. Reading the enclosing function's is
// a capture the builder has no slot for, so it is refused where it is written
// rather than typed here and refused there; `tests/types/` has no negative
// half, so this is the note rather than the fixture.

// Passed on to another function that takes one.
const relay = function (a: number): number {
  return width(arguments);
};
console.log(relay(1));

// `typeof` it, which is what a program tests before it uses one.
const kind = function (a: number): string {
  const v = arguments[0];
  return typeof v;
};
console.log(kind(5), kind(0));
