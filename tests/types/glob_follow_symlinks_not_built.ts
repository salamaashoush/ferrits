// ferrits-refuses: `globSync`'s `followSymlinks` is not built
//
// Node's walk leaves a link alone under `**` unless this option says
// otherwise, and following one is a branch of that walk with a second cache
// and a cycle check of its own. It was not transcribed with the rest, and a
// walk that took the option and ignored it would answer a smaller tree than
// node's and look as if it had worked. So the option is refused by name.
//
// `tests/conformance/fs_glob.ts` holds what a link does without it.
import { globSync } from "node:fs";

console.log(globSync("**", { followSymlinks: true }).length);
