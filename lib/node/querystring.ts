// `node:querystring` — pure TypeScript implementation over `encodeURIComponent`,
// `decodeURIComponent`, `TextEncoder`/`TextDecoder`, and `Object.create(null)`.

export interface StringifyOptions {
  encodeURIComponent?: ((str: string) => string) | undefined;
}

export interface ParseOptions {
  maxKeys?: number | undefined;
  decodeURIComponent?: ((str: string) => string) | undefined;
}

function hexVal(c: number): number {
  if (c >= 48 && c <= 57) return c - 48; // '0'-'9'
  if (c >= 65 && c <= 70) return c - 55; // 'A'-'F'
  if (c >= 97 && c <= 102) return c - 87; // 'a'-'f'
  return -1;
}

let sharedEncoder: TextEncoder | undefined;
let sharedDecoder: TextDecoder | undefined;

function getEncoder(): TextEncoder {
  if (sharedEncoder === undefined) {
    sharedEncoder = new TextEncoder();
  }
  return sharedEncoder;
}

function getDecoder(): TextDecoder {
  if (sharedDecoder === undefined) {
    sharedDecoder = new TextDecoder("utf-8");
  }
  return sharedDecoder;
}

export function unescapeBuffer(s: string, decodeSpaces?: boolean): Buffer {
  const src = getEncoder().encode(s);
  const n = src.length;
  const out = Buffer.allocUnsafe(n);
  let k = 0;
  let i = 0;
  while (i < n) {
    const c = src[i]!;
    if (decodeSpaces && c === 43) {
      // '+' -> ' '
      out[k++] = 32;
      i++;
      continue;
    }
    if (c === 37 && i + 2 < n) {
      // '%XX'
      const hi = hexVal(src[i + 1]!);
      const lo = hexVal(src[i + 2]!);
      if (hi >= 0 && lo >= 0) {
        out[k++] = (hi << 4) | lo;
        i += 3;
        continue;
      }
    }
    out[k++] = c;
    i++;
  }
  return k === n ? out : out.subarray(0, k);
}

export function escape(str: string): string {
  return encodeURIComponent(str);
}

export function unescape(str: string): string {
  if (str.indexOf("%") < 0) return str;
  try {
    return decodeURIComponent(str);
  } catch {
    return getDecoder().decode(unescapeBuffer(str, false));
  }
}

function decodeToken(str: string): string {
  const hasPct = str.indexOf("%") >= 0;
  const hasPlus = str.indexOf("+") >= 0;
  if (!hasPct && !hasPlus) return str;
  const spaced = hasPlus ? str.replaceAll("+", " ") : str;
  return hasPct ? unescape(spaced) : spaced;
}

export function parse(
  str: string,
  sep?: string | null,
  eq?: string | null,
  options?: ParseOptions,
): Record<string, unknown> {
  const out: Record<string, unknown> = Object.create(null);
  if (typeof str !== "string" || str.length === 0) return out;

  const s = typeof sep === "string" && sep.length > 0 ? sep : "&";
  const e = typeof eq === "string" && eq.length > 0 ? eq : "=";
  const sn = s.length;
  const en = e.length;
  const maxKeys =
    options !== undefined && options.maxKeys !== undefined
      ? options.maxKeys
      : 1000;
  const customDecode =
    options !== undefined ? options.decodeURIComponent : undefined;

  const n = str.length;
  let keys = 0;
  let pos = 0;

  while (pos <= n) {
    const nextSep = str.indexOf(s, pos);
    const end = nextSep >= 0 ? nextSep : n;

    if (end > pos) {
      if (maxKeys > 0 && keys >= maxKeys) break;
      keys++;

      const eqAt = str.indexOf(e, pos);
      const hasEq = eqAt >= 0 && eqAt < end;
      const rawKey = hasEq ? str.slice(pos, eqAt) : str.slice(pos, end);
      const rawVal = hasEq ? str.slice(eqAt + en, end) : "";

      let key: string;
      let val: string;
      if (customDecode !== undefined) {
        key = customDecode(rawKey.indexOf("+") >= 0 ? rawKey.replaceAll("+", " ") : rawKey);
        val =
          rawVal.length > 0
            ? customDecode(rawVal.indexOf("+") >= 0 ? rawVal.replaceAll("+", " ") : rawVal)
            : "";
      } else {
        key = decodeToken(rawKey);
        val = rawVal.length > 0 ? decodeToken(rawVal) : "";
      }

      const prev = out[key];
      if (prev === undefined) {
        out[key] = val;
      } else if (Array.isArray(prev)) {
        (prev as unknown[]).push(val);
      } else {
        out[key] = [prev, val];
      }
    }

    if (nextSep < 0) break;
    pos = nextSep + sn;
  }

  return out;
}

function encodePrimitive(v: unknown, enc: (s: string) => string): string {
  if (typeof v === "string") return v.length > 0 ? enc(v) : "";
  if (typeof v === "number") return Number.isFinite(v) ? enc(String(v)) : "";
  if (typeof v === "boolean") return v ? "true" : "false";
  if (typeof v === "bigint") return String(v);
  return "";
}

export function stringify(
  obj?: any,
  sep?: string | null,
  eq?: string | null,
  options?: StringifyOptions,
): string {
  if (obj === null || obj === undefined || typeof obj !== "object") {
    return "";
  }

  const s = typeof sep === "string" && sep.length > 0 ? sep : "&";
  const e = typeof eq === "string" && eq.length > 0 ? eq : "=";
  const enc =
    options !== undefined && options.encodeURIComponent !== undefined
      ? options.encodeURIComponent
      : escape;

  const entries = Object.entries(obj);
  const parts: string[] = [];

  for (let i = 0; i < entries.length; i++) {
    const entry = entries[i]!;
    const key = entry[0];
    const val = entry[1];
    const ks = enc(key) + e;

    if (Array.isArray(val)) {
      for (let j = 0; j < val.length; j++) {
        parts.push(ks + encodePrimitive(val[j], enc));
      }
    } else {
      parts.push(ks + encodePrimitive(val, enc));
    }
  }

  return parts.join(s);
}

export const decode = parse;
export const encode = stringify;
