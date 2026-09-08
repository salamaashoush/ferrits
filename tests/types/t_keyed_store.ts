// `o[k] = v` where `k` is a name known here is the store `o.k = v` is, on a
// layout and on a class alike, with no lookup at run time. A `const` string
// is a name that way, which is how Effect marks a value with the symbol it
// is keyed by: `self[ReferenceTypeId] = ReferenceTypeId`.
const TypeId = "~effect/Reference";
interface Ref { [TypeId]: string; key: string }
class Counted { [TypeId]: string = "seed"; count = 0; }

const r: Ref = { [TypeId]: "seed", key: "k" };
r[TypeId] = TypeId;
const c = new Counted();
c[TypeId] = TypeId;
c["count"] += 2;
c["count"] *= 5;
const o = { [TypeId]: "x", n: 1 };
o[TypeId] = "y";
o["n"] = o["n"] + 1;
console.log(r[TypeId], r.key, c[TypeId], c.count, o[TypeId], o.n);
