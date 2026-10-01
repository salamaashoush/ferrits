// A built-in module held as a value: `globalThis.process`, a binding to one,
// `typeof import("node:path")` as a field, `getBuiltinModule` with the
// specifier written at the call, and the optional chains a library guards
// them with.

interface Builtin {
  readonly path: typeof import("node:path");
  readonly os: typeof import("node:os");
}
const proc = globalThis.process;
const p2 = process;
function cwdOf(p: typeof process): string { return p.cwd(); }
console.log(proc.argv.length > 0, typeof proc.env.HOME, p2.platform === proc.platform, cwdOf(proc) === process.cwd());
const b: Builtin = { path: globalThis.process.getBuiltinModule("node:path"), os: process.getBuiltinModule("node:os") };
console.log(b.path.join("a", "b"), typeof b.os.homedir());
let dirent: import("node:fs").Dirent | undefined;
console.log(dirent === undefined);

const proc2 = globalThis.process;
if (proc2?.argv?.[1] && proc2.argv.length > 1) console.log("has argv[1]");
const home = proc2.getBuiltinModule("node:os")?.homedir();
console.log(typeof home, globalThis.process?.env?.NO_SUCH_VAR ?? "unset");
const hasNode = typeof globalThis.process?.getBuiltinModule === "function";
console.log(hasNode);
globalThis.process.exitCode = 0;

interface Builtin2 { readonly path: typeof import("node:path"); readonly os: typeof import("node:os") }
const builtin2: Builtin2 = { path: process.getBuiltinModule("node:path"), os: process.getBuiltinModule("node:os") };
function where2(dir: string): string {
  const { join, dirname, sep } = builtin2.path;
  return join(dirname(dir), "x") + sep + typeof builtin2.os.homedir();
}
const { stdout: out } = globalThis.process;
out.write(where2("/a/b/c") + "\n");
