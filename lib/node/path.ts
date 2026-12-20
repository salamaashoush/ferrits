// Overlay over `ferrits:internal/path` adding `path.win32` while keeping POSIX
// operations on the native Tier-1 `runtime/path.c` byte kernel.
import {
  basename,
  dirname,
  extname,
  format,
  isAbsolute,
  join,
  matchesGlob,
  normalize,
  parse,
  relative,
  resolve,
  toNamespacedPath,
} from "./path/win32.ts";
import type { FormatInputPathObject, ParsedPath } from "./path/win32.ts";

class Win32Path {
  readonly sep = "\\";
  readonly delimiter = ";";
  resolve(...args: string[]): string { return resolve(...args); }
  normalize(p: string): string { return normalize(p); }
  isAbsolute(p: string): boolean { return isAbsolute(p); }
  join(...args: string[]): string { return join(...args); }
  relative(from: string, to: string): string { return relative(from, to); }
  toNamespacedPath(p: string): string { return toNamespacedPath(p); }
  dirname(p: string): string { return dirname(p); }
  basename(p: string, suffix?: string): string { return basename(p, suffix); }
  extname(p: string): string { return extname(p); }
  format(obj: FormatInputPathObject): string { return format(obj); }
  parse(p: string): ParsedPath { return parse(p); }
  matchesGlob(p: string, pattern: string): boolean { return matchesGlob(p, pattern); }
}

export const win32 = new Win32Path();
