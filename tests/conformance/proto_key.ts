// bun-diverges: bun sets the prototype for the shorthand `{ __proto__ }` too,
// where the standard makes only the written-out `__proto__: v` do it. node is
// right and this follows node; bun answers `x` and a null-prototype object.
// `__proto__` in an object literal, which means two different things depending
// on how it is spelled.
//
// Written out, `{ __proto__: v }` sets the prototype and is not a key at all:
// node answers `[]` to `Object.keys` and `{}` to `JSON.stringify`. Every other
// spelling is an ordinary own property. This compiler has no prototype for a
// literal to set, so the written-out form is refused by name and the rest are
// built; what is pinned here is that the rest agree with node exactly, because
// a refusal is only worth anything if its near neighbours are right.
//
// `crates/ferrits/src/loader.rs` refuses the same key in an imported JSON file, where it
// means the opposite: there it is an own property and here it is not.

// Shorthand. The name is a binding and the property is its own.
const __proto__ = 7;
const shorthand = { x: 1, __proto__ };
console.log(Object.keys(shorthand).join(","), shorthand.__proto__);
console.log(JSON.stringify(shorthand));

// A method named `__proto__`, which is also an own property.
const method = {
  x: 1,
  __proto__(): number {
    return 3;
  },
};
console.log(Object.keys(method).join(","), method.__proto__());

// A class field takes the name without any of this applying to it.
class Holder {
  __proto__: number;
  constructor(n: number) {
    this.__proto__ = n;
  }
  read(): number {
    return this.__proto__;
  }
}
const held = new Holder(9);
console.log(held.read(), held.__proto__);
