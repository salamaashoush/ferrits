// A class is an object type, and an interface extending one is ordinary:
// `interface YieldableError extends Error, Pipeable, Inspectable` is what
// Effect writes for the protocol every one of its failures joins, and node's
// `Error` is a class here rather than a layout. What the interface inherits is
// the class's data members, which is what a value of it carries; the surface's
// own methods are reached through the receiver as on any value of that class.
interface Labelled {
  label: string;
}

interface Failure extends Error, Labelled {}

const failed: Failure = { name: "E", message: "went wrong", label: "first" };
console.log(failed.name, failed.message, failed.label);

function describe(f: Failure): string { return f.label + ":" + f.message; }
console.log(describe(failed));
