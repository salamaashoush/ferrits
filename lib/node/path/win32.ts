// Node's `node:path/win32` (Windows path algorithms in pure TypeScript).

export const sep = "\\";
export const delimiter = ";";

export interface ParsedPath {
  root: string;
  dir: string;
  base: string;
  ext: string;
  name: string;
}

export interface FormatInputPathObject {
  root?: string;
  dir?: string;
  base?: string;
  ext?: string;
  name?: string;
}

function isPathSeparator(code: number): boolean {
  return code === 47 /* / */ || code === 92 /* \ */;
}

function isWindowsDeviceRoot(code: number): boolean {
  return (code >= 65 && code <= 90) || (code >= 97 && code <= 122);
}

function normalizeString(path: string, allowAboveRoot: boolean): string {
  let res = "";
  let lastSegmentLength = 0;
  let lastSlash = -1;
  let dots = 0;
  let code = 0;
  for (let i = 0; i <= path.length; ++i) {
    if (i < path.length) {
      code = path.charCodeAt(i);
    } else if (isPathSeparator(code)) {
      break;
    } else {
      code = 47;
    }

    if (isPathSeparator(code)) {
      if (lastSlash === i - 1 || dots === 1) {
        // NOOP
      } else if (dots === 2) {
        if (
          res.length < 2 ||
          lastSegmentLength !== 2 ||
          res.charCodeAt(res.length - 1) !== 46 ||
          res.charCodeAt(res.length - 2) !== 46
        ) {
          if (res.length > 2) {
            const lastSlashIndex = res.lastIndexOf("\\");
            if (lastSlashIndex === -1) {
              res = "";
              lastSegmentLength = 0;
            } else {
              res = res.slice(0, lastSlashIndex);
              lastSegmentLength = res.length - 1 - res.lastIndexOf("\\");
            }
            lastSlash = i;
            dots = 0;
            continue;
          } else if (res.length !== 0) {
            res = "";
            lastSegmentLength = 0;
            lastSlash = i;
            dots = 0;
            continue;
          }
        }
        if (allowAboveRoot) {
          res += res.length > 0 ? "\\.." : "..";
          lastSegmentLength = 2;
        }
      } else {
        if (res.length > 0) {
          res += "\\" + path.slice(lastSlash + 1, i);
        } else {
          res = path.slice(lastSlash + 1, i);
        }
        lastSegmentLength = i - lastSlash - 1;
      }
      lastSlash = i;
      dots = 0;
    } else if (code === 46 && dots !== -1) {
      ++dots;
    } else {
      dots = -1;
    }
  }
  return res;
}

export function normalize(path: string): string {
  const len = path.length;
  if (len === 0) return ".";
  let rootEnd = 0;
  let device: string | undefined;
  let isAbs = false;
  const code = path.charCodeAt(0);

  if (len === 1) {
    return isPathSeparator(code) ? "\\" : path;
  }
  if (isPathSeparator(code)) {
    isAbs = true;
    if (isPathSeparator(path.charCodeAt(1))) {
      let j = 2;
      let last = j;
      while (j < len && !isPathSeparator(path.charCodeAt(j))) j++;
      if (j < len && j !== last) {
        const firstPart = path.slice(last, j);
        last = j;
        while (j < len && isPathSeparator(path.charCodeAt(j))) j++;
        if (j < len && j !== last) {
          last = j;
          while (j < len && !isPathSeparator(path.charCodeAt(j))) j++;
          if (j === len) {
            return "\\\\" + firstPart + "\\" + path.slice(last) + "\\";
          }
          if (j !== last) {
            device = "\\\\" + firstPart + "\\" + path.slice(last, j);
            rootEnd = j;
          }
        }
      }
    } else {
      rootEnd = 1;
    }
  } else if (isWindowsDeviceRoot(code) && path.charCodeAt(1) === 58) {
    device = path.slice(0, 2);
    rootEnd = 2;
    if (len > 2 && isPathSeparator(path.charCodeAt(2))) {
      isAbs = true;
      rootEnd = 3;
    }
  }

  let tail = rootEnd < len ? normalizeString(path.slice(rootEnd), !isAbs) : "";
  if (tail.length === 0 && !isAbs) tail = ".";
  if (tail.length > 0 && isPathSeparator(path.charCodeAt(len - 1))) tail += "\\";
  if (device === undefined) {
    return isAbs ? "\\" + tail : tail;
  }
  return isAbs ? device + "\\" + tail : device + tail;
}

export function isAbsolute(path: string): boolean {
  const len = path.length;
  if (len === 0) return false;
  const code = path.charCodeAt(0);
  if (isPathSeparator(code)) return true;
  if (len > 2 && isWindowsDeviceRoot(code) && path.charCodeAt(1) === 58) {
    return isPathSeparator(path.charCodeAt(2));
  }
  return false;
}

export function join(...args: string[]): string {
  if (args.length === 0) return ".";
  let joined: string | undefined;
  let firstPart: string | undefined;
  for (let i = 0; i < args.length; ++i) {
    const arg = args[i]!;
    if (arg.length > 0) {
      if (joined === undefined) {
        joined = firstPart = arg;
      } else {
        joined += "\\" + arg;
      }
    }
  }
  if (joined === undefined) return ".";

  let needsReplace = true;
  let slashCount = 0;
  if (firstPart !== undefined && isPathSeparator(firstPart.charCodeAt(0))) {
    ++slashCount;
    const firstLen = firstPart.length;
    if (firstLen > 1 && isPathSeparator(firstPart.charCodeAt(1))) {
      ++slashCount;
      if (firstLen > 2) {
        if (isPathSeparator(firstPart.charCodeAt(2))) ++slashCount;
        else needsReplace = false;
      }
    }
  }
  if (needsReplace) {
    while (slashCount < joined.length && isPathSeparator(joined.charCodeAt(slashCount))) {
      slashCount++;
    }
    if (slashCount >= 2) {
      joined = "\\" + joined.slice(slashCount);
    }
  }
  return normalize(joined);
}

export function resolve(...args: string[]): string {
  let resolvedDevice = "";
  let resolvedTail = "";
  let resolvedAbsolute = false;

  for (let i = args.length - 1; i >= -1; i--) {
    let path: string;
    if (i >= 0) {
      path = args[i]!;
      if (path.length === 0) continue;
    } else if (resolvedDevice.length === 0) {
      path = process.cwd();
    } else {
      path = process.cwd();
      if (
        path.slice(0, 2).toLowerCase() !== resolvedDevice.toLowerCase() &&
        path.charCodeAt(2) === 92
      ) {
        path = resolvedDevice + "\\";
      }
    }

    const len = path.length;
    let rootEnd = 0;
    let device = "";
    let isAbs = false;
    const code = path.charCodeAt(0);

    if (len === 1) {
      if (isPathSeparator(code)) {
        rootEnd = 1;
        isAbs = true;
      }
    } else if (isPathSeparator(code)) {
      isAbs = true;
      if (isPathSeparator(path.charCodeAt(1))) {
        let j = 2;
        let last = j;
        while (j < len && !isPathSeparator(path.charCodeAt(j))) j++;
        if (j < len && j !== last) {
          const firstPart = path.slice(last, j);
          last = j;
          while (j < len && isPathSeparator(path.charCodeAt(j))) j++;
          if (j < len && j !== last) {
            last = j;
            while (j < len && !isPathSeparator(path.charCodeAt(j))) j++;
            if (j === len || j !== last) {
              device = "\\\\" + firstPart + "\\" + path.slice(last, j);
              rootEnd = j;
            }
          }
        }
      } else {
        rootEnd = 1;
      }
    } else if (isWindowsDeviceRoot(code) && path.charCodeAt(1) === 58) {
      device = path.slice(0, 2);
      rootEnd = 2;
      if (len > 2 && isPathSeparator(path.charCodeAt(2))) {
        isAbs = true;
        rootEnd = 3;
      }
    }

    if (device.length > 0) {
      if (resolvedDevice.length > 0) {
        if (device.toLowerCase() !== resolvedDevice.toLowerCase()) continue;
      } else {
        resolvedDevice = device;
      }
    }

    if (resolvedAbsolute) {
      if (resolvedDevice.length > 0) break;
    } else {
      resolvedTail = path.slice(rootEnd) + "\\" + resolvedTail;
      resolvedAbsolute = isAbs;
      if (isAbs && resolvedDevice.length > 0) break;
    }
  }

  resolvedTail = normalizeString(resolvedTail, !resolvedAbsolute);
  return resolvedAbsolute
    ? resolvedDevice + "\\" + resolvedTail
    : resolvedDevice + resolvedTail || ".";
}

export function relative(from: string, to: string): string {
  if (from === to) return "";
  const fromOrig = resolve(from);
  const toOrig = resolve(to);
  if (fromOrig === toOrig) return "";
  const fromLow = fromOrig.toLowerCase();
  const toLow = toOrig.toLowerCase();
  if (fromLow === toLow) return "";

  let fromStart = 0;
  while (fromStart < fromLow.length && fromLow.charCodeAt(fromStart) === 92) fromStart++;
  let fromEnd = fromLow.length;
  while (fromEnd - 1 > fromStart && fromLow.charCodeAt(fromEnd - 1) === 92) fromEnd--;
  const fromLen = fromEnd - fromStart;

  let toStart = 0;
  while (toStart < toLow.length && toLow.charCodeAt(toStart) === 92) toStart++;
  let toEnd = toLow.length;
  while (toEnd - 1 > toStart && toLow.charCodeAt(toEnd - 1) === 92) toEnd--;
  const toLen = toEnd - toStart;

  const length = fromLen < toLen ? fromLen : toLen;
  let lastCommonSep = -1;
  let i = 0;
  for (; i < length; i++) {
    const fromCode = fromLow.charCodeAt(fromStart + i);
    if (fromCode !== toLow.charCodeAt(toStart + i)) break;
    if (fromCode === 92) lastCommonSep = i;
  }

  if (i !== length) {
    if (lastCommonSep === -1) return toOrig;
  } else {
    if (toLen > length) {
      if (toLow.charCodeAt(toStart + i) === 92) return toOrig.slice(toStart + i + 1);
      if (i === 2) return toOrig.slice(toStart + i);
    }
    if (fromLen > length) {
      if (fromLow.charCodeAt(fromStart + i) === 92) lastCommonSep = i;
      else if (i === 2) lastCommonSep = 3;
    }
    if (lastCommonSep === -1) lastCommonSep = 0;
  }

  let out = "";
  for (i = fromStart + lastCommonSep + 1; i <= fromEnd; ++i) {
    if (i === fromEnd || fromLow.charCodeAt(i) === 92) {
      out += out.length === 0 ? ".." : "\\..";
    }
  }
  toStart += lastCommonSep;
  if (out.length > 0) return out + toOrig.slice(toStart, toEnd);
  if (toOrig.charCodeAt(toStart) === 92) ++toStart;
  return toOrig.slice(toStart, toEnd);
}

export function toNamespacedPath(path: string): string {
  if (path.length === 0) return path;
  const resolvedPath = resolve(path);
  if (resolvedPath.length <= 2) return path;
  if (resolvedPath.charCodeAt(0) === 92) {
    if (resolvedPath.charCodeAt(1) === 92) {
      const code = resolvedPath.charCodeAt(2);
      if (code !== 63 /* ? */ && code !== 46 /* . */) {
        return "\\\\?\\UNC\\" + resolvedPath.slice(2);
      }
    }
  } else if (
    isWindowsDeviceRoot(resolvedPath.charCodeAt(0)) &&
    resolvedPath.charCodeAt(1) === 58 &&
    resolvedPath.charCodeAt(2) === 92
  ) {
    return "\\\\?\\" + resolvedPath;
  }
  return path;
}

export function dirname(path: string): string {
  const len = path.length;
  if (len === 0) return ".";
  let rootEnd = -1;
  let offset = 0;
  const code = path.charCodeAt(0);

  if (len === 1) {
    return isPathSeparator(code) ? path : ".";
  }
  if (isPathSeparator(code)) {
    rootEnd = offset = 1;
    if (isPathSeparator(path.charCodeAt(1))) {
      let j = 2;
      let last = j;
      while (j < len && !isPathSeparator(path.charCodeAt(j))) j++;
      if (j < len && j !== last) {
        last = j;
        while (j < len && isPathSeparator(path.charCodeAt(j))) j++;
        if (j < len && j !== last) {
          last = j;
          while (j < len && !isPathSeparator(path.charCodeAt(j))) j++;
          if (j === len) return path;
          if (j !== last) rootEnd = offset = j + 1;
        }
      }
    }
  } else if (isWindowsDeviceRoot(code) && path.charCodeAt(1) === 58) {
    rootEnd = len > 2 && isPathSeparator(path.charCodeAt(2)) ? 3 : 2;
    offset = rootEnd;
  }

  let end = -1;
  let matchedSlash = true;
  for (let i = len - 1; i >= offset; --i) {
    if (isPathSeparator(path.charCodeAt(i))) {
      if (!matchedSlash) {
        end = i;
        break;
      }
    } else {
      matchedSlash = false;
    }
  }

  if (end === -1) {
    if (rootEnd === -1) return ".";
    end = rootEnd;
  }
  return path.slice(0, end);
}

export function basename(path: string, suffix?: string): string {
  let start = 0;
  let end = -1;
  let matchedSlash = true;

  if (path.length >= 2 && isWindowsDeviceRoot(path.charCodeAt(0)) && path.charCodeAt(1) === 58) {
    start = 2;
  }

  if (suffix !== undefined && suffix.length > 0 && suffix.length <= path.length) {
    if (suffix === path) return "";
    let extIdx = suffix.length - 1;
    let firstNonSlashEnd = -1;
    for (let i = path.length - 1; i >= start; --i) {
      const code = path.charCodeAt(i);
      if (isPathSeparator(code)) {
        if (!matchedSlash) {
          start = i + 1;
          break;
        }
      } else {
        if (firstNonSlashEnd === -1) {
          matchedSlash = false;
          firstNonSlashEnd = i + 1;
        }
        if (extIdx >= 0) {
          if (code === suffix.charCodeAt(extIdx)) {
            if (--extIdx === -1) end = i;
          } else {
            extIdx = -1;
            end = firstNonSlashEnd;
          }
        }
      }
    }
    if (start === end) end = firstNonSlashEnd;
    else if (end === -1) end = path.length;
    return path.slice(start, end);
  }

  for (let i = path.length - 1; i >= start; --i) {
    if (isPathSeparator(path.charCodeAt(i))) {
      if (!matchedSlash) {
        start = i + 1;
        break;
      }
    } else if (end === -1) {
      matchedSlash = false;
      end = i + 1;
    }
  }
  if (end === -1) return "";
  return path.slice(start, end);
}

export function extname(path: string): string {
  let start = 0;
  let startDot = -1;
  let startPart = 0;
  let end = -1;
  let matchedSlash = true;
  let preDotState = 0;

  if (path.length >= 2 && path.charCodeAt(1) === 58 && isWindowsDeviceRoot(path.charCodeAt(0))) {
    start = startPart = 2;
  }

  for (let i = path.length - 1; i >= start; --i) {
    const code = path.charCodeAt(i);
    if (isPathSeparator(code)) {
      if (!matchedSlash) {
        startPart = i + 1;
        break;
      }
      continue;
    }
    if (end === -1) {
      matchedSlash = false;
      end = i + 1;
    }
    if (code === 46) {
      if (startDot === -1) startDot = i;
      else if (preDotState !== 1) preDotState = 1;
    } else if (startDot !== -1) {
      preDotState = -1;
    }
  }

  if (
    startDot === -1 ||
    end === -1 ||
    preDotState === 0 ||
    (preDotState === 1 && startDot === end - 1 && startDot === startPart + 1)
  ) {
    return "";
  }
  return path.slice(startDot, end);
}

export function format(pathObject: FormatInputPathObject): string {
  const dir = pathObject.dir ?? pathObject.root ?? "";
  const base =
    pathObject.base ??
    ((pathObject.name ?? "") +
      (pathObject.ext && !pathObject.ext.startsWith(".") ? "." + pathObject.ext : (pathObject.ext ?? "")));
  if (!dir) return base;
  return dir === pathObject.root ? dir + base : dir + "\\" + base;
}

export function parse(path: string): ParsedPath {
  const ret: ParsedPath = { root: "", dir: "", base: "", ext: "", name: "" };
  const len = path.length;
  if (len === 0) return ret;

  let rootEnd = 0;
  let code = path.charCodeAt(0);
  if (len === 1) {
    if (isPathSeparator(code)) {
      ret.root = ret.dir = path;
      return ret;
    }
    ret.base = ret.name = path;
    return ret;
  }
  if (isPathSeparator(code)) {
    rootEnd = 1;
    if (isPathSeparator(path.charCodeAt(1))) {
      let j = 2;
      let last = j;
      while (j < len && !isPathSeparator(path.charCodeAt(j))) j++;
      if (j < len && j !== last) {
        last = j;
        while (j < len && isPathSeparator(path.charCodeAt(j))) j++;
        if (j < len && j !== last) {
          last = j;
          while (j < len && !isPathSeparator(path.charCodeAt(j))) j++;
          if (j === len) rootEnd = j;
          else if (j !== last) rootEnd = j + 1;
        }
      }
    }
  } else if (isWindowsDeviceRoot(code) && path.charCodeAt(1) === 58) {
    if (len <= 2) {
      ret.root = ret.dir = path;
      return ret;
    }
    rootEnd = 2;
    if (isPathSeparator(path.charCodeAt(2))) {
      if (len === 3) {
        ret.root = ret.dir = path;
        return ret;
      }
      rootEnd = 3;
    }
  }
  if (rootEnd > 0) ret.root = path.slice(0, rootEnd);

  let startDot = -1;
  let startPart = rootEnd;
  let end = -1;
  let matchedSlash = true;
  let i = path.length - 1;
  let preDotState = 0;

  for (; i >= rootEnd; --i) {
    code = path.charCodeAt(i);
    if (isPathSeparator(code)) {
      if (!matchedSlash) {
        startPart = i + 1;
        break;
      }
      continue;
    }
    if (end === -1) {
      matchedSlash = false;
      end = i + 1;
    }
    if (code === 46) {
      if (startDot === -1) startDot = i;
      else if (preDotState !== 1) preDotState = 1;
    } else if (startDot !== -1) {
      preDotState = -1;
    }
  }

  if (end !== -1) {
    if (
      startDot === -1 ||
      preDotState === 0 ||
      (preDotState === 1 && startDot === end - 1 && startDot === startPart + 1)
    ) {
      ret.base = ret.name = path.slice(startPart, end);
    } else {
      ret.name = path.slice(startPart, startDot);
      ret.base = path.slice(startPart, end);
      ret.ext = path.slice(startDot, end);
    }
  }

  if (startPart > 0 && startPart !== rootEnd) {
    ret.dir = path.slice(0, startPart - 1);
  } else {
    ret.dir = ret.root;
  }
  return ret;
}

function globMatch(str: string, pat: string): boolean {
  let si = 0;
  let pi = 0;
  let starPi = -1;
  let starSi = -1;
  let doubleStar = false;
  while (si < str.length) {
    if (pi < pat.length && pat.charCodeAt(pi) === 42 /* * */) {
      const isDouble = pi + 1 < pat.length && pat.charCodeAt(pi + 1) === 42;
      doubleStar = isDouble;
      starPi = isDouble ? pi + 2 : pi + 1;
      starSi = si;
      pi = starPi;
    } else if (
      pi < pat.length &&
      (pat.charCodeAt(pi) === 63 /* ? */
        ? str.charCodeAt(si) !== 47
        : pat.charCodeAt(pi) === str.charCodeAt(si))
    ) {
      si++;
      pi++;
    } else if (starPi !== -1 && (doubleStar || str.charCodeAt(starSi) !== 47)) {
      starSi++;
      si = starSi;
      pi = starPi;
    } else {
      return false;
    }
  }
  while (pi < pat.length && pat.charCodeAt(pi) === 42) pi++;
  return pi === pat.length;
}

export function matchesGlob(path: string, pattern: string): boolean {
  const normPath = path.replaceAll("\\", "/").toLowerCase();
  const normPat = pattern.replaceAll("\\", "/").toLowerCase();
  return globMatch(normPath, normPat);
}

export default {
  sep,
  delimiter,
  resolve,
  normalize,
  isAbsolute,
  join,
  relative,
  toNamespacedPath,
  dirname,
  basename,
  extname,
  format,
  parse,
  matchesGlob,
};
