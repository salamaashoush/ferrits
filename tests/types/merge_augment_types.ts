// Module augmentation, the half that adds only types: the members merge into
// an interface the module already exports, add nothing at run time, and are
// what middleware in node is typed with. The half that adds an export is
// `merge_module_augment.ts` and stays refused, because node and bun refuse it.
import { make } from "./merge_augment_lib.ts";

declare module "./merge_augment_lib.ts" {
  interface Request {
    user?: string;
  }
}

const r = make();
r.user = "sashoush";
console.log(r.url, r.user);
