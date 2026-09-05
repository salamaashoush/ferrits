// A generic function reached through a namespace import, which is the idiom a
// library exporting one module per data structure writes. This path knew only
// the export list's `func`, which a generic name is not in: its body is
// compiled once per set of type arguments and there is no one signature to
// export. `Ns.map(...)` read as "`map` is not a function".
import * as L from "./g_arrow_ns_lib.ts";

console.log(L.firstFn([1, 2, 3]), L.firstFn(["a", "b"]));
console.log(L.firstArrow([10, 20]), L.firstArrow(["x", "y"]));
console.log(L.count([1, 2, 3]), L.count(["a"]));
