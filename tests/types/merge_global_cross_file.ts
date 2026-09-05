// The other side of `merge_global_shim.ts`: it declares nothing itself and
// still has the members, because the shim is in the graph.
import { loaded } from "./merge_global_shim.ts";

console.log(loaded);
console.log([1, 2, 3].second());
console.log(["x", "y", "z"].second());

const m = new Map<string, number>();
m.set("a", 1);
console.log(m.getOr("a", 0), m.getOr("b", 42));
