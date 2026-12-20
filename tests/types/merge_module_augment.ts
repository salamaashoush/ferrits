// ferrits-refuses: a program cannot add an export to `node:path`
//
// The half of module augmentation that adds an export, refused because node
// and bun refuse it too: clean under `tsc` and then `SyntaxError: The
// requested module 'node:path' does not provide an export named 'twice'`.
// There is no behaviour to match. The other half, which adds only types, is
// `merge_augment_types.ts` and is a gap rather than a divergence.
declare module "node:path" {
  export function twice(p: string): string;
}

import { twice } from "node:path";

console.log(twice("a"));
