// What an error the runtime builds carries, which is what node's does and
// nothing beside it. A failed call into the system has its `errno` and `code`
// whichever way the program reached the module, `process.getBuiltinModule`
// being one; and an error that is not a failed call has neither, read as
// `undefined` rather than as the zero a field nothing wrote starts at.
//
// Whether there is an `errno` is what is printed, not the number: a platform
// numbers its own, and `ENOENT` is the name every one of them agrees on.
const builtin = { fs: process.getBuiltinModule("node:fs") };

function fields(label: string, run: () => void): void {
  try {
    run();
    console.log(label, "did not throw");
  } catch (error) {
    const e = error as { name?: string; code?: string; errno?: number; port?: number };
    console.log(label, e.name, e.code, typeof e.errno, e.port);
  }
}

fields("system", () => builtin.fs.readFileSync("/nonexistent/file"));
fields("syntax", () => JSON.parse("{"));
fields("uri", () => decodeURIComponent("%"));
fields("thrown", () => {
  throw new RangeError("out of range");
});
