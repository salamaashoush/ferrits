// A third file, which declares nothing and implements nothing and has both
// members because the other two are in its graph.
import { patched } from "./merge_split_impl.ts";

console.log(patched);
console.log([9, 8, 7].head());
console.log("hey".shout());
