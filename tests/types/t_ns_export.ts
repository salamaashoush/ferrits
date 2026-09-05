// A namespace of types imported by its own name. The member is registered flat
// in the declaring file, as `Repeat.Options`, and an importer writing
// `import type { Repeat }` had only the local name to go on: the export list
// knew nothing about a namespace, so the import read "not exported by" and
// every use of a member under it followed. Effect writes `export declare
// namespace Repeat` beside the `const` it describes, twenty times over.
import type { Repeat } from "./t_ns_export_lib.ts";
import { zero } from "./t_ns_export_lib.ts";

const o: Repeat.Options<string> = { times: 2, seed: "s" };
const k: Repeat.Kind = "one";
const d: Repeat.Inner.Deep = 7;

console.log(o.times, o.seed, k, d, zero);
