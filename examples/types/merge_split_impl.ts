// The implementation half, in a file that is not the one that declared it.
// The two are paired across the whole graph rather than within a file, so
// which file each lives in does not matter and neither does the order.
import { declared } from "./merge_split_decl.ts";

Array.prototype.head = function () {
  return this[0];
};

String.prototype.shout = function () {
  return this.toUpperCase() + "!";
};

export const patched = declared;
