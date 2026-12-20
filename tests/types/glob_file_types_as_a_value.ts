// ferrits-refuses: `globSync` needs `withFileTypes` written out at the call
//
// Whether a `glob` answers paths or entries is its result type, and node's
// own declarations say so with an overload per literal. For a flag that
// arrives as a value they answer `Dirent[] | string[]`, a list nothing can be
// read out of without asking each element which it is, and the walk here is
// told which to build where the call is compiled. So the flag is refused
// unless it is written, by the name of the option.
//
// `tests/conformance/fs_glob.ts` is the other half: both literals, held to
// node.
import { globSync } from "node:fs";

const entries: boolean = process.argv.length > 2;
const found = globSync("*", { withFileTypes: entries });
console.log(found.length);
