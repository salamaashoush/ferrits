// node's modules held in one object, so a file reaches them through a value
// rather than an import of its own. Both threads import this file, and each
// has the object it made.
export interface Builtin {
  readonly workers: typeof import("node:worker_threads");
  readonly url: typeof import("node:url");
}

export const builtin: Builtin = {
  workers: process.getBuiltinModule("node:worker_threads"),
  url: process.getBuiltinModule("node:url"),
};
