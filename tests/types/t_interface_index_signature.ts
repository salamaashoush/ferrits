// An interface whose one member is an index signature is a name for a record,
// which is what the `type` spelling beside it has always been. Only the alias
// asked `index_value`, so the interface reported that an index signature and
// named properties have no single representation, there being no named
// properties. Effect writes the interface form for `JsonSchema`, `JsonObject`
// and `References`.
interface Counts { readonly [name: string]: number }
type CountsAlias = { readonly [name: string]: number };

const declared: Counts = { one: 1, two: 2 };
const aliased: CountsAlias = declared;
console.log(declared["one"], aliased["two"], Object.keys(aliased).length);

// A base makes it a mixture again, and so does a second declaration adding a
// named property, both of which stay a layout.
interface Sized { size: number; }
interface Named extends Sized { label: string; }
const named: Named = { size: 3, label: "box" };
console.log(named.size, named.label);
