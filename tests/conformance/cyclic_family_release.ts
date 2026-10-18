// A class the collector watches buffered through one class of its family and
// let go through another: every class of the family leaves a buffered block to
// the collector, so the release that frees it is never one that does not know.
abstract class Kind { flags: number; constructor(f: number) { this.flags = f; } }
abstract class UnionOrIntersection extends Kind { types: Kind[] = []; }
class Union extends UnionOrIntersection {}
class Intersection extends UnionOrIntersection {}
class Intrinsic extends Kind {}
function typesOf(t: Kind): Kind[] { return (t as UnionOrIntersection).types; }
const u = new Union(1); u.types.push(new Intrinsic(2), new Intrinsic(3));
const i = new Intersection(4); i.types.push(u);
let n = 0;
for (let r = 0; r < 100; r++) { const x = new Intersection(r); x.types.push(new Union(r), u); n += typesOf(x).length; }
console.log(n, typesOf(i).length, typesOf(u).length);
