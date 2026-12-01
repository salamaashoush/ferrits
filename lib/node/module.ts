// `node:module` overlay: compile-cache stubs beside the compiler-answered
// `builtinModules`, `isBuiltin`, `constants`, and refused runtime-loader entries.
//
// A compiled binary has no JavaScript to cache, so `enableCompileCache` answers
// with Node's `DISABLED` status (3) and writes nothing.

export * from "tsllvm:internal/module";

export interface EnableCompileCacheOptions {
  directory?: string;
  portable?: boolean;
}

export interface EnableCompileCacheResult {
  status: number;
  message?: string;
  directory?: string;
}

export function enableCompileCache(
  _options?: string | EnableCompileCacheOptions,
): EnableCompileCacheResult {
  return {
    status: 3,
    message: "Disabled: a compiled program has no compile cache",
  };
}

export function flushCompileCache(): void {}

export function getCompileCacheDir(): string | undefined {
  return undefined;
}
