// irreconcilable: `Object` and `Array` are not values here, so the constructor of a record or an array has nothing to answer with.
//
// `x.constructor` is the class an object was made by. For an object of a
// class nothing extends that is known while compiling and is the class
// itself, as node answers. A record's is `Object` and an array's is `Array`
// in node, and neither is a value in this build; the class of an object
// whose type has subclasses is the object's own to say, which is not built.
// Each of those stops the program with a `TypeError` where it is read rather
// than answer a function that is not the one node would.
const record: Record<string, number> = { a: 1 };
try {
  console.log(record.constructor.name);
} catch (error) {
  console.log((error as Error).name);
}
