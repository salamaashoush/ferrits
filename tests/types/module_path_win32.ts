// `node:path/win32` is implemented under `lib/node/path/win32.ts`.
import win32 from "node:path/win32";

console.log(win32.sep, win32.join("a", "b"));
