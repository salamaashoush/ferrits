// `node:module` overlay: compile-cache, CommonJS wrapper helpers, `globalPaths`,
// `syncBuiltinESMExports`, `findPackageJSON`, and `SourceMap` beside the compiler-answered
// `builtinModules`, `isBuiltin`, `constants`, and refused runtime-loader entries.

import * as fs from "node:fs";
import * as path from "node:path";
import * as internalModule from "ferrits:internal/module";

export * from "ferrits:internal/module";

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

export const wrapper: [string, string] = [
  "(function (exports, require, module, __filename, __dirname) { ",
  "\n});",
];

export function wrap(script: string): string {
  return wrapper[0] + script + wrapper[1];
}

export const globalPaths: string[] = [];

export function syncBuiltinESMExports(): void {}

export function findPackageJSON(specifier: string, base?: string): string | undefined {
  let start = base ?? process.cwd();
  if (start.startsWith("file://")) {
    start = start.slice(7);
  }
  if (specifier.startsWith(".") || specifier.startsWith("/")) {
    start = path.resolve(path.dirname(start), specifier);
  }
  let dir = start;
  try {
    if (fs.existsSync(dir) && !fs.statSync(dir).isDirectory()) {
      dir = path.dirname(dir);
    }
  } catch {
    dir = path.dirname(dir);
  }
  for (;;) {
    const candidate = path.join(dir, "package.json");
    if (fs.existsSync(candidate)) return candidate;
    const parent = path.dirname(dir);
    if (parent === dir) return undefined;
    dir = parent;
  }
}

export interface SourceMapPayload {
  file: string;
  version: number;
  sources: string[];
  sourcesContent?: string[];
  names: string[];
  mappings: string;
  sourceRoot?: string;
}

export interface SourceMapping {
  generatedLine: number;
  generatedColumn: number;
  originalSource: string;
  originalLine: number;
  originalColumn: number;
  name?: string;
}

export class SourceMap {
  readonly payload: SourceMapPayload;
  readonly lineLengths: number[];

  constructor(payload: SourceMapPayload, lineLengths?: number[]) {
    this.payload = payload;
    this.lineLengths = lineLengths ? lineLengths.slice() : [];
  }

  findEntry(_lineOffset: number, _columnOffset: number): Partial<SourceMapping> {
    return {};
  }

  findOrigin(_lineNumber: number, _columnNumber: number): Partial<SourceMapping> {
    return {};
  }
}

export function findSourceMap(_path: string): SourceMap | undefined {
  return undefined;
}

export class Module {
  id: string;
  path: string;
  exports: Record<string, unknown> = {};
  filename: string | null = null;
  loaded = false;
  children: Module[] = [];
  paths: string[] = [];
  parent: Module | null = null;
  isPreloading = false;

  static get builtinModules(): string[] {
    return internalModule.builtinModules;
  }

  static isBuiltin(moduleName: string): boolean {
    return internalModule.isBuiltin(moduleName);
  }

  static syncBuiltinESMExports = syncBuiltinESMExports;
  static wrap = wrap;
  static wrapper = wrapper;
  static globalPaths = globalPaths;
  static enableCompileCache = enableCompileCache;
  static flushCompileCache = flushCompileCache;
  static getCompileCacheDir = getCompileCacheDir;
  static findPackageJSON = findPackageJSON;
  static findSourceMap = findSourceMap;
  static SourceMap = SourceMap;
  static _cache: Record<string, Module> = {};
  static _extensions: Record<string, unknown> = {};

  static get Module(): typeof Module {
    return Module;
  }

  static _nodeModulePaths(from: string): string[] {
    const resolved = path.resolve(from);
    if (resolved === "/") return ["/node_modules"];
    const paths: string[] = [];
    let dir = resolved;
    for (;;) {
      if (path.basename(dir) !== "node_modules") {
        paths.push(path.join(dir, "node_modules"));
      }
      const parent = path.dirname(dir);
      if (parent === dir) break;
      dir = parent;
    }
    return paths;
  }

  constructor(id = "", parent?: Module | null) {
    this.id = id;
    this.path = path.dirname(id);
    this.parent = parent ?? null;
    if (parent && parent.children) {
      parent.children.push(this);
    }
  }

  load(filename: string): void {
    this.filename = filename;
    this.paths = Module._nodeModulePaths(path.dirname(filename));
    const err = new Error(`Cannot find module '${filename}'`);
    throw err;
  }

  require(id: string): unknown {
    if (typeof id !== "string" || id.length === 0) {
      throw new TypeError("The argument 'id' must be a non-empty string");
    }
    throw new Error(`Cannot find module '${id}'`);
  }
}
