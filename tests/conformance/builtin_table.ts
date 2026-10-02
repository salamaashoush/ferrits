// A table of node's modules loaded on first read, the way a CLI keeps its
// startup small: an object asserted to hold one module per property, each
// defined by a getter. A module's namespace is the one value its type names,
// so the table holds each whatever defines it, and a specifier the program
// computes looks the module up as it runs.
interface Builtin {
  readonly fs: typeof import("node:fs");
  readonly path: typeof import("node:path");
}

const MODULES: Record<keyof Builtin, string> = { fs: "node:fs", path: "node:path" };

const builtin = {} as Builtin;
for (const [name, id] of Object.entries(MODULES)) {
  Object.defineProperty(builtin, name, {
    configurable: true,
    enumerable: true,
    get: () => {
      const found = globalThis.process?.getBuiltinModule?.(id);
      if (!found) throw new Error(`no ${id}`);
      Object.defineProperty(builtin, name, { value: found, enumerable: true });
      return found;
    },
  });
}

console.log(builtin.path.join("a", "b"), builtin.fs.existsSync("."));
const { sep } = builtin.path;
console.log(sep, Object.keys(builtin).join(","));
const spelled = ["node:", "zlib"].join("");
console.log(!!process.getBuiltinModule(spelled), process.getBuiltinModule(spelled + "x") === undefined);
