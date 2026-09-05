// tsllvm-refuses: `node:path/win32` is not one of the node modules this compiler implements
//
// `node:path/posix` is an alias for `path.posix`, which is the surface
// `node:path` already is on this platform. `node:path/win32` has no surface
// behind it: answering it with the posix one would give `/` to a program that
// asked for `\`, and building it is a second set of algorithms with nothing
// comparing them against Windows. So it stays unimplemented, which is the
// refusal above rather than a wrong separator at run time.
import win32 from "node:path/win32";

console.log(win32.sep, win32.join("a", "b"));
