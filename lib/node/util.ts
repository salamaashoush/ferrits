// `node:util`: the table under `ferrits:internal/util`, plus the utilities
// written in TypeScript over it.

import { NodeTypeError } from "./internal/errors.ts";

export * from "ferrits:internal/util";

export function aborted(signal: AbortSignal, _resource?: unknown): Promise<void> {
  if (signal.aborted) return Promise.resolve();
  return new Promise<void>((resolve) => {
    const onAbort = (_ev: Event): void => {
      signal.removeEventListener("abort", onAbort);
      resolve();
    };
    signal.addEventListener("abort", onAbort);
  });
}

export function transferableAbortController(): AbortController {
  return new AbortController();
}

export function transferableAbortSignal(signal: AbortSignal): AbortSignal {
  return signal;
}

export function deprecate<T extends (...args: any[]) => any>(
  fn: T,
  msg: string,
  code?: string,
): T {
  let warned = false;
  const wrapped = (...args: any[]): any => {
    if (!warned) {
      warned = true;
      const prefix = code ? `[${code}] ` : "";
      process.stderr.write(`(node:${process.pid}) ${prefix}DeprecationWarning: ${msg}\n`);
    }
    return fn(...args);
  };
  return wrapped as unknown as T;
}

function matchDebugPattern(pattern: string, section: string): boolean {
  if (pattern === "*") return true;
  if (!pattern.includes("*")) return pattern === section;
  const parts = pattern.split("*");
  let pos = 0;
  for (let i = 0; i < parts.length; i++) {
    const part = parts[i]!;
    if (part.length === 0) continue;
    const idx = section.indexOf(part, pos);
    if (idx === -1) return false;
    if (i === 0 && idx !== 0) return false;
    pos = idx + part.length;
  }
  const last = parts[parts.length - 1]!;
  if (last.length > 0) {
    return section.endsWith(last);
  }
  return true;
}

function isDebugEnabled(section: string): boolean {
  const env = process.env["NODE_DEBUG"];
  if (!env) return false;
  const target = section.toLowerCase();
  const entries = env.split(",");
  for (let i = 0; i < entries.length; i++) {
    const pat = entries[i]!.trim().toLowerCase();
    if (pat.length > 0 && matchDebugPattern(pat, target)) return true;
  }
  return false;
}

export interface DebugLogger {
  (msg: string, ...param: any[]): void;
  enabled: boolean;
}

function formatDebugValue(v: any): string {
  if (typeof v === "string") return v;
  if (typeof v === "number" || typeof v === "boolean" || v === null || v === undefined) {
    return String(v);
  }
  try {
    return JSON.stringify(v);
  } catch {
    return String(v);
  }
}

function formatDebug(fmt: string, params: any[]): string {
  if (params.length === 0) return fmt;
  let out = "";
  let argIdx = 0;
  let i = 0;
  while (i < fmt.length) {
    if (fmt[i] === "%" && i + 1 < fmt.length && argIdx < params.length) {
      const next = fmt[i + 1]!;
      if (next === "%") {
        out += "%";
        i += 2;
        continue;
      }
      if (next === "s") {
        out += String(params[argIdx++]!);
        i += 2;
        continue;
      }
      if (next === "d" || next === "f") {
        out += String(Number(params[argIdx++]!));
        i += 2;
        continue;
      }
      if (next === "i") {
        out += String(Math.trunc(Number(params[argIdx++]!)));
        i += 2;
        continue;
      }
      if (next === "j" || next === "o" || next === "O") {
        out += formatDebugValue(params[argIdx++]!);
        i += 2;
        continue;
      }
    }
    out += fmt[i]!;
    i++;
  }
  while (argIdx < params.length) {
    out += " " + formatDebugValue(params[argIdx++]!);
  }
  return out;
}

export function debuglog(section: string, cb?: (fn: DebugLogger) => void): DebugLogger {
  const upper = section.toUpperCase();
  const enabled = isDebugEnabled(section);
  let initialized = false;
  const fn = (msg: string, ...params: any[]): void => {
    if (!initialized) {
      initialized = true;
      if (cb) cb(logger);
    }
    if (!enabled) return;
    const text = formatDebug(msg, params);
    process.stderr.write(`${upper} ${process.pid}: ${text}\n`);
  };
  const logger = Object.assign(fn, { enabled });
  return logger;
}

export function promisify<T>(
  fn: (...args: any[]) => void,
): (...args: any[]) => Promise<T> {
  return (...args: any[]): Promise<T> => {
    return new Promise<T>((resolve, reject) => {
      fn(...args, (err: any, value: T) => {
        if (err != null) reject(err);
        else resolve(value);
      });
    });
  };
}

export function callbackify<T>(
  fn: (...args: any[]) => Promise<T>,
): (...args: any[]) => void {
  return (...args: any[]): void => {
    const cb = args.pop();
    if (typeof cb !== "function") {
      throw new NodeTypeError("ERR_INVALID_ARG_TYPE", "The last argument must be of type function");
    }
    fn(...args).then(
      (value: T) => {
        cb(null, value);
      },
      (reason: any) => {
        cb(reason == null ? new Error("Promise was rejected with a falsy value") : reason);
      },
    );
  };
}

export interface ParseArgsOptionConfig {
  type: "string" | "boolean";
  short?: string;
  multiple?: boolean;
  default?: string | boolean | string[] | boolean[];
}

export interface ParseArgsConfig {
  args?: string[];
  options?: Record<string, ParseArgsOptionConfig>;
  strict?: boolean;
  allowPositionals?: boolean;
  allowNegative?: boolean;
  tokens?: boolean;
}

export interface ParseArgsToken {
  kind: "option" | "positional" | "option-terminator";
  index: number;
  name?: string;
  rawName?: string;
  value?: string;
  inlineValue?: boolean;
}

export interface ParseArgsResult {
  values: Record<string, any>;
  positionals: string[];
  tokens?: ParseArgsToken[];
}

export function parseArgs(config?: ParseArgsConfig): ParseArgsResult {
  const cfg = config ?? {};
  const inputArgs = cfg.args ?? process.argv.slice(2);
  const options = cfg.options ?? {};
  const strict = cfg.strict ?? true;
  const allowPositionals = cfg.allowPositionals ?? !strict;
  const allowNegative = cfg.allowNegative ?? false;
  const wantTokens = cfg.tokens ?? false;

  const shortToLong: Record<string, string> = Object.create(null);
  const optNames = Object.keys(options);
  for (let i = 0; i < optNames.length; i++) {
    const longName = optNames[i]!;
    const opt = options[longName]!;
    if (opt.short !== undefined) {
      if (opt.short.length !== 1) {
        throw new NodeTypeError(
          "ERR_INVALID_ARG_VALUE",
          `Option '${longName}' short '${opt.short}' must be a single character`,
        );
      }
      shortToLong[opt.short] = longName;
    }
  }

  const values: Record<string, any> = Object.create(null);
  const positionals: string[] = [];
  const tokens: ParseArgsToken[] = [];

  const recordValue = (name: string, val: string | boolean, multiple: boolean): void => {
    if (multiple) {
      const prev = values[name];
      if (Array.isArray(prev)) {
        prev.push(val);
      } else {
        values[name] = [val];
      }
    } else {
      values[name] = val;
    }
  };

  let idx = 0;
  let afterTerminator = false;
  while (idx < inputArgs.length) {
    const arg = inputArgs[idx]!;
    if (afterTerminator) {
      if (!allowPositionals) {
        throw new NodeTypeError(
          "ERR_PARSE_ARGS_UNEXPECTED_POSITIONAL",
          `Unexpected argument '${arg}'. This command does not take positional arguments`,
        );
      }
      positionals.push(arg);
      if (wantTokens) tokens.push({ kind: "positional", index: idx, value: arg });
      idx++;
      continue;
    }
    if (arg === "--") {
      afterTerminator = true;
      if (wantTokens) tokens.push({ kind: "option-terminator", index: idx });
      idx++;
      continue;
    }
    if (arg.startsWith("--")) {
      const eq = arg.indexOf("=");
      const rawName = eq === -1 ? arg : arg.slice(0, eq);
      const inlineVal = eq === -1 ? undefined : arg.slice(eq + 1);
      const hasInline = eq !== -1;
      let longName = rawName.slice(2);
      let negated = false;
      let opt = Object.hasOwn(options, longName) ? options[longName] : undefined;
      if (!opt && allowNegative && longName.startsWith("no-")) {
        const base = longName.slice(3);
        const baseOpt = Object.hasOwn(options, base) ? options[base] : undefined;
        if (baseOpt && baseOpt.type === "boolean") {
          longName = base;
          opt = baseOpt;
          negated = true;
        }
      }
      if (!opt) {
        if (strict) {
          throw new NodeTypeError("ERR_PARSE_ARGS_UNKNOWN_OPTION", `Unknown option '${rawName}'`);
        }
        if (hasInline) {
          recordValue(longName, inlineVal as string, false);
          if (wantTokens) tokens.push({ kind: "option", name: longName, rawName, index: idx, value: inlineVal, inlineValue: true });
        } else {
          recordValue(longName, true, false);
          if (wantTokens) tokens.push({ kind: "option", name: longName, rawName, index: idx, value: undefined, inlineValue: undefined });
        }
        idx++;
        continue;
      }
      const multiple = opt.multiple === true;
      if (opt.type === "boolean") {
        if (hasInline && strict) {
          throw new NodeTypeError("ERR_PARSE_ARGS_INVALID_OPTION_VALUE", `Option '${rawName}' does not take an argument`);
        }
        recordValue(longName, !negated, multiple);
        if (wantTokens) tokens.push({ kind: "option", name: longName, rawName, index: idx, value: undefined, inlineValue: undefined });
        idx++;
      } else {
        if (hasInline) {
          recordValue(longName, inlineVal as string, multiple);
          if (wantTokens) tokens.push({ kind: "option", name: longName, rawName, index: idx, value: inlineVal, inlineValue: true });
          idx++;
        } else if (idx + 1 < inputArgs.length) {
          const nextVal = inputArgs[idx + 1]!;
          recordValue(longName, nextVal, multiple);
          if (wantTokens) tokens.push({ kind: "option", name: longName, rawName, index: idx, value: nextVal, inlineValue: false });
          idx += 2;
        } else if (strict) {
          throw new NodeTypeError("ERR_PARSE_ARGS_INVALID_OPTION_VALUE", `Option '${rawName} <value>' argument missing`);
        } else {
          recordValue(longName, "", multiple);
          idx++;
        }
      }
      continue;
    }
    if (arg.length > 1 && arg.startsWith("-")) {
      const chars = arg.slice(1);
      let j = 0;
      let consumedNext = false;
      while (j < chars.length) {
        const ch = chars[j]!;
        const rawName = "-" + ch;
        const longName = shortToLong[ch];
        if (!longName) {
          if (strict) {
            throw new NodeTypeError("ERR_PARSE_ARGS_UNKNOWN_OPTION", `Unknown option '${rawName}'`);
          }
          recordValue(ch, true, false);
          if (wantTokens) tokens.push({ kind: "option", name: ch, rawName, index: idx, value: undefined, inlineValue: undefined });
          j++;
          continue;
        }
        const opt = options[longName]!;
        const multiple = opt.multiple === true;
        if (opt.type === "boolean") {
          recordValue(longName, true, multiple);
          if (wantTokens) tokens.push({ kind: "option", name: longName, rawName, index: idx, value: undefined, inlineValue: undefined });
          j++;
        } else {
          if (j + 1 < chars.length) {
            const attached = chars.slice(j + 1);
            recordValue(longName, attached, multiple);
            if (wantTokens) tokens.push({ kind: "option", name: longName, rawName, index: idx, value: attached, inlineValue: true });
            j = chars.length;
          } else if (idx + 1 < inputArgs.length) {
            const nextVal = inputArgs[idx + 1]!;
            recordValue(longName, nextVal, multiple);
            if (wantTokens) tokens.push({ kind: "option", name: longName, rawName, index: idx, value: nextVal, inlineValue: false });
            consumedNext = true;
            j++;
          } else if (strict) {
            throw new NodeTypeError("ERR_PARSE_ARGS_INVALID_OPTION_VALUE", `Option '${rawName}, --${longName} <value>' argument missing`);
          } else {
            recordValue(longName, "", multiple);
            j++;
          }
        }
      }
      idx += consumedNext ? 2 : 1;
      continue;
    }
    if (!allowPositionals) {
      throw new NodeTypeError(
        "ERR_PARSE_ARGS_UNEXPECTED_POSITIONAL",
        `Unexpected argument '${arg}'. This command does not take positional arguments`,
      );
    }
    positionals.push(arg);
    if (wantTokens) tokens.push({ kind: "positional", index: idx, value: arg });
    idx++;
  }

  for (let i = 0; i < optNames.length; i++) {
    const longName = optNames[i]!;
    const opt = options[longName]!;
    if (opt.default !== undefined && !Object.hasOwn(values, longName)) {
      values[longName] = opt.default;
    }
  }

  if (wantTokens) {
    return { values, positionals, tokens };
  }
  return { values, positionals };
}

export { debuglog as debug };

export function isArray(value: unknown): value is unknown[] {
  return Array.isArray(value);
}

const SIGNAL_NUMBERS: Record<string, number> = {
  SIGHUP: 1,
  SIGINT: 2,
  SIGQUIT: 3,
  SIGILL: 4,
  SIGTRAP: 5,
  SIGABRT: 6,
  SIGIOT: 6,
  SIGBUS: 7,
  SIGFPE: 8,
  SIGKILL: 9,
  SIGUSR1: 10,
  SIGSEGV: 11,
  SIGUSR2: 12,
  SIGPIPE: 13,
  SIGALRM: 14,
  SIGTERM: 15,
  SIGSTKFLT: 16,
  SIGCHLD: 17,
  SIGCONT: 18,
  SIGSTOP: 19,
  SIGTSTP: 20,
  SIGTTIN: 21,
  SIGTTOU: 22,
  SIGURG: 23,
  SIGXCPU: 24,
  SIGXFSZ: 25,
  SIGVTALRM: 26,
  SIGPROF: 27,
  SIGWINCH: 28,
  SIGIO: 29,
  SIGPOLL: 29,
  SIGPWR: 30,
  SIGSYS: 31,
};

export function convertProcessSignalToExitCode(signalCode: string): number {
  const num = SIGNAL_NUMBERS[signalCode];
  if (num === undefined) {
    throw new NodeTypeError("ERR_UNKNOWN_SIGNAL", `Unknown signal: ${signalCode}`);
  }
  return 128 + num;
}

export function setTraceSigInt(_enable: boolean): void {
  // No-op in AOT binary without V8 inspector stack sampling.
}

export interface DebounceOptions {
  leading?: boolean;
  trailing?: boolean;
  maxWait?: number;
  signal?: AbortSignal;
}

export function debounce<T extends (...args: any[]) => any>(
  fn: T,
  wait = 0,
  options?: DebounceOptions,
): (...args: any[]) => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const leading = options?.leading ?? false;
  const trailing = options?.trailing ?? true;
  return (...args: any[]): void => {
    const callNow = leading && timer === undefined;
    if (timer !== undefined) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = undefined;
      if (trailing && !callNow) {
        fn(...args);
      }
    }, wait);
    if (callNow) {
      fn(...args);
    }
  };
}

export interface ThrottleOptions {
  signal?: AbortSignal;
}

export function throttle<T extends (...args: any[]) => any>(
  fn: T,
  limit: number,
  interval: number,
  _options?: ThrottleOptions,
): (...args: any[]) => any {
  const timestamps: number[] = [];
  return (...args: any[]): any => {
    const now = Date.now();
    while (timestamps.length > 0 && now - timestamps[0]! >= interval) {
      timestamps.shift();
    }
    if (timestamps.length < limit) {
      timestamps.push(now);
      return fn(...args);
    }
    return undefined;
  };
}

// Myers / LCS line-or-element diff matching Node's `util.diff(actual, expected)`:
// op 0 = equal, 1 = actual only, -1 = expected only.
export function diff(actual: string | string[], expected: string | string[]): [number, string][] {
  const a: string[] = typeof actual === "string" ? Array.from(actual) : actual;
  const b: string[] = typeof expected === "string" ? Array.from(expected) : expected;
  const m = a.length;
  const n = b.length;
  // Build LCS DP table bottom-up.
  const dp: number[][] = [];
  for (let i = 0; i <= m; i++) {
    const row: number[] = [];
    for (let j = 0; j <= n; j++) row.push(0);
    dp.push(row);
  }
  for (let i = m - 1; i >= 0; i--) {
    const row = dp[i]!;
    const nextRow = dp[i + 1]!;
    const ai = a[i]!;
    for (let j = n - 1; j >= 0; j--) {
      if (ai === b[j]!) {
        row[j] = nextRow[j + 1]! + 1;
      } else {
        const down = nextRow[j]!;
        const right = row[j + 1]!;
        row[j] = down >= right ? down : right;
      }
    }
  }
  const out: [number, string][] = [];
  let i = 0;
  let j = 0;
  while (i < m && j < n) {
    if (a[i]! === b[j]!) {
      out.push([0, a[i]!]);
      i++;
      j++;
    } else if (dp[i + 1]![j]! >= dp[i]![j + 1]!) {
      out.push([1, a[i]!]);
      i++;
    } else {
      out.push([-1, b[j]!]);
      j++;
    }
  }
  while (i < m) out.push([1, a[i++]!]);
  while (j < n) out.push([-1, b[j++]!]);
  return out;
}

// WHATWG MIME Sniffing Standard `MIMEParams` and `MIMEType`.

function isHttpTokenCodePoint(c: number): boolean {
  if ((c >= 0x30 && c <= 0x39) || (c >= 0x41 && c <= 0x5A) || (c >= 0x61 && c <= 0x7A)) {
    return true;
  }
  return (
    c === 0x21 || c === 0x23 || c === 0x24 || c === 0x25 || c === 0x26 ||
    c === 0x27 || c === 0x2A || c === 0x2B || c === 0x2D || c === 0x2E ||
    c === 0x5E || c === 0x5F || c === 0x60 || c === 0x7C || c === 0x7E
  );
}

function isHttpToken(s: string): boolean {
  if (s.length === 0) return false;
  for (let i = 0; i < s.length; i++) {
    if (!isHttpTokenCodePoint(s.charCodeAt(i))) return false;
  }
  return true;
}

function isHttpQuotedStringTokenCodePoint(c: number): boolean {
  return c === 0x09 || (c >= 0x20 && c <= 0x7E) || (c >= 0x80 && c <= 0xFF);
}

function isValidParamValue(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    if (!isHttpQuotedStringTokenCodePoint(s.charCodeAt(i))) return false;
  }
  return true;
}

function isHttpWhitespace(c: number): boolean {
  return c === 0x09 || c === 0x0A || c === 0x0D || c === 0x20;
}

function trimHttpWhitespace(s: string): string {
  let start = 0;
  let end = s.length;
  while (start < end && isHttpWhitespace(s.charCodeAt(start))) start++;
  while (end > start && isHttpWhitespace(s.charCodeAt(end - 1))) end--;
  return s.slice(start, end);
}

function serializeMimeParamValue(val: string): string {
  if (val.length > 0 && isHttpToken(val)) return val;
  let out = '"';
  for (let i = 0; i < val.length; i++) {
    const ch = val[i]!;
    if (ch === '"' || ch === "\\") out += "\\" + ch;
    else out += ch;
  }
  return out + '"';
}

export class MIMEParams {
  private readonly map: Map<string, string> = new Map<string, string>();

  delete(name: string): void {
    this.map.delete(name);
  }

  get(name: string): string | null {
    const v = this.map.get(name);
    return v === undefined ? null : v;
  }

  has(name: string): boolean {
    return this.map.has(name);
  }

  set(name: string, value: string): void {
    const key = String(name);
    const val = String(value);
    if (!isHttpToken(key)) {
      throw new NodeTypeError("ERR_INVALID_MIME_SYNTAX", `Invalid MIME parameter name: ${key}`);
    }
    if (!isValidParamValue(val)) {
      throw new NodeTypeError("ERR_INVALID_MIME_SYNTAX", `Invalid MIME parameter value: ${val}`);
    }
    this.map.set(key, val);
  }

  entries(): IterableIterator<[string, string]> {
    return this.map.entries();
  }

  keys(): IterableIterator<string> {
    return this.map.keys();
  }

  values(): IterableIterator<string> {
    return this.map.values();
  }

  [Symbol.iterator](): IterableIterator<[string, string]> {
    return this.map.entries();
  }

  toString(): string {
    let out = "";
    let first = true;
    for (const [k, v] of this.map.entries()) {
      if (!first) out += ";";
      first = false;
      out += k + "=" + serializeMimeParamValue(v);
    }
    return out;
  }

  toJSON(): string {
    return this.toString();
  }
}

export class MIMEType {
  private _type: string;
  private _subtype: string;
  readonly params: MIMEParams = new MIMEParams();

  constructor(input: string) {
    const trimmed = trimHttpWhitespace(String(input));
    const slash = trimmed.indexOf("/");
    if (slash <= 0) {
      throw new NodeTypeError("ERR_INVALID_MIME_SYNTAX", `Invalid MIME type: ${input}`);
    }
    const rawType = trimmed.slice(0, slash);
    if (!isHttpToken(rawType)) {
      throw new NodeTypeError("ERR_INVALID_MIME_SYNTAX", `Invalid MIME type: ${input}`);
    }
    let pos = slash + 1;
    let semi = trimmed.indexOf(";", pos);
    const rawSubtypeEnd = semi === -1 ? trimmed.length : semi;
    let rawSubtype = trimmed.slice(pos, rawSubtypeEnd);
    let endTrim = rawSubtype.length;
    while (endTrim > 0 && isHttpWhitespace(rawSubtype.charCodeAt(endTrim - 1))) endTrim--;
    rawSubtype = rawSubtype.slice(0, endTrim);
    if (!isHttpToken(rawSubtype)) {
      throw new NodeTypeError("ERR_INVALID_MIME_SYNTAX", `Invalid MIME subtype: ${input}`);
    }
    this._type = rawType.toLowerCase();
    this._subtype = rawSubtype.toLowerCase();

    if (semi !== -1) {
      pos = semi + 1;
      const len = trimmed.length;
      while (pos < len) {
        while (pos < len && isHttpWhitespace(trimmed.charCodeAt(pos))) pos++;
        if (pos >= len) break;
        const nameStart = pos;
        while (pos < len && trimmed.charCodeAt(pos) !== 0x3B && trimmed.charCodeAt(pos) !== 0x3D) {
          pos++;
        }
        const paramName = trimmed.slice(nameStart, pos).toLowerCase();
        if (pos < len && trimmed.charCodeAt(pos) === 0x3B) {
          pos++;
          continue;
        }
        if (pos >= len) break;
        pos++; // skip '='
        let paramValue = "";
        if (pos < len && trimmed.charCodeAt(pos) === 0x22 /* " */) {
          pos++;
          while (pos < len) {
            const c = trimmed.charCodeAt(pos);
            if (c === 0x22) {
              pos++;
              break;
            }
            if (c === 0x5C /* \ */) {
              pos++;
              if (pos < len) {
                paramValue += trimmed[pos]!;
                pos++;
              } else {
                paramValue += "\\";
              }
            } else {
              paramValue += trimmed[pos]!;
              pos++;
            }
          }
          while (pos < len && trimmed.charCodeAt(pos) !== 0x3B) pos++;
          if (pos < len) pos++;
        } else {
          const valStart = pos;
          while (pos < len && trimmed.charCodeAt(pos) !== 0x3B) pos++;
          let valEnd = pos;
          while (valEnd > valStart && isHttpWhitespace(trimmed.charCodeAt(valEnd - 1))) valEnd--;
          paramValue = trimmed.slice(valStart, valEnd);
          if (pos < len) pos++;
        }
        if (
          paramName.length > 0 &&
          isHttpToken(paramName) &&
          isValidParamValue(paramValue) &&
          !this.params.has(paramName)
        ) {
          this.params.set(paramName, paramValue);
        }
      }
    }
  }

  static parse(input: string): MIMEType | null {
    try {
      return new MIMEType(input);
    } catch {
      return null;
    }
  }

  get type(): string {
    return this._type;
  }

  set type(value: string) {
    const s = String(value);
    if (!isHttpToken(s)) {
      throw new NodeTypeError("ERR_INVALID_MIME_SYNTAX", `Invalid MIME type: ${s}`);
    }
    this._type = s.toLowerCase();
  }

  get subtype(): string {
    return this._subtype;
  }

  set subtype(value: string) {
    const s = String(value);
    if (!isHttpToken(s)) {
      throw new NodeTypeError("ERR_INVALID_MIME_SYNTAX", `Invalid MIME subtype: ${s}`);
    }
    this._subtype = s.toLowerCase();
  }

  get essence(): string {
    return `${this._type}/${this._subtype}`;
  }

  toString(): string {
    const p = this.params.toString();
    return p.length > 0 ? `${this._type}/${this._subtype};${p}` : `${this._type}/${this._subtype}`;
  }

  toJSON(): string {
    return this.toString();
  }
}

export function inherits(ctor: any, superCtor: any): void {
  if (ctor === undefined || ctor === null) {
    throw new NodeTypeError("ERR_INVALID_ARG_TYPE", 'The "ctor" argument must be of type function');
  }
  if (superCtor === undefined || superCtor === null) {
    throw new NodeTypeError("ERR_INVALID_ARG_TYPE", 'The "superCtor" argument must be of type function');
  }
  if (superCtor.prototype === undefined) {
    throw new NodeTypeError("ERR_INVALID_ARG_TYPE", 'The "superCtor.prototype" property must be an object');
  }
  ctor.super_ = superCtor;
  Object.setPrototypeOf(ctor.prototype, superCtor.prototype);
}

export interface CallSiteObject {
  functionName: string;
  scriptId: string;
  scriptName: string;
  lineNumber: number;
  columnNumber: number;
  column: number;
}

export interface CallSiteOptions {
  sourceMap?: boolean;
}

export function getCallSites(
  frameCountOrOptions?: number | CallSiteOptions,
  _options?: CallSiteOptions,
): CallSiteObject[] {
  let frameCount = 10;
  if (typeof frameCountOrOptions === "number") {
    if (!Number.isInteger(frameCountOrOptions) || frameCountOrOptions < 1 || frameCountOrOptions > 200) {
      throw new RangeError(`The value of "frameCount" is out of range. It must be >= 1 and <= 200. Received ${frameCountOrOptions}`);
    }
    frameCount = frameCountOrOptions;
  }
  const stack = new Error().stack ?? "";
  const lines = stack.split("\n");
  const sites: CallSiteObject[] = [];
  for (let i = 1; i < lines.length && sites.length < frameCount; i++) {
    const raw = lines[i]!.trim();
    if (!raw.startsWith("at ")) continue;
    const body = raw.slice(3).trim();
    let functionName = "";
    let loc = body;
    const open = body.lastIndexOf("(");
    if (open !== -1 && body.endsWith(")")) {
      functionName = body.slice(0, open).trim();
      loc = body.slice(open + 1, -1);
    }
    if (functionName === "getCallSites") continue;
    let scriptName = loc;
    let lineNumber = 0;
    let columnNumber = 0;
    const lastColon = loc.lastIndexOf(":");
    if (lastColon > 0) {
      const colVal = Number(loc.slice(lastColon + 1));
      const prevColon = loc.lastIndexOf(":", lastColon - 1);
      if (!Number.isNaN(colVal) && prevColon > 0) {
        const lineVal = Number(loc.slice(prevColon + 1, lastColon));
        if (!Number.isNaN(lineVal)) {
          scriptName = loc.slice(0, prevColon);
          lineNumber = lineVal;
          columnNumber = colVal;
        }
      }
    }
    const site: CallSiteObject = {
      functionName,
      scriptId: "0",
      scriptName,
      lineNumber,
      columnNumber,
      column: columnNumber,
    };
    sites.push(site);
  }
  return sites;
}

function partialMatchInner(a: unknown, b: unknown, seenA: unknown[], seenB: unknown[]): boolean {
  if (Object.is(a, b)) return true;
  if (a === null || b === null || typeof a !== "object" || typeof b !== "object") {
    return false;
  }
  for (let i = 0; i < seenA.length; i++) {
    if (seenA[i] === a && seenB[i] === b) return true;
  }
  seenA.push(a);
  seenB.push(b);
  try {
    if (b instanceof Date) {
      return a instanceof Date && Object.is(a.getTime(), b.getTime());
    }
    if (b instanceof RegExp) {
      return a instanceof RegExp && a.source === b.source && a.flags === b.flags && a.lastIndex === b.lastIndex;
    }
    if (b instanceof Error) {
      if (!(a instanceof Error)) return false;
      if (a.name !== b.name || a.message !== b.message) return false;
    }
    if (ArrayBuffer.isView(b)) {
      if (!ArrayBuffer.isView(a)) return false;
      const ua = new Uint8Array(a.buffer, a.byteOffset, a.byteLength);
      const ub = new Uint8Array(b.buffer, b.byteOffset, b.byteLength);
      if (ub.length > ua.length) return false;
      let ai = 0;
      for (let bi = 0; bi < ub.length; bi++) {
        const target = ub[bi]!;
        while (ai < ua.length && ua[ai]! !== target) ai++;
        if (ai >= ua.length) return false;
        ai++;
      }
      return true;
    }
    if (Array.isArray(b)) {
      if (!Array.isArray(a) || b.length > a.length) return false;
      let ai = 0;
      for (let bi = 0; bi < b.length; bi++) {
        let matched = false;
        while (ai < a.length) {
          if (partialMatchInner(a[ai], b[bi], seenA, seenB)) {
            ai++;
            matched = true;
            break;
          }
          ai++;
        }
        if (!matched) return false;
      }
      return true;
    }
    if (b instanceof Set) {
      if (!(a instanceof Set) || b.size > a.size) return false;
      const aItems: unknown[] = [];
      for (const v of a) aItems.push(v);
      const used: boolean[] = new Array(aItems.length).fill(false);
      for (const bv of b) {
        let found = false;
        for (let i = 0; i < aItems.length; i++) {
          if (!used[i] && partialMatchInner(aItems[i], bv, seenA, seenB)) {
            used[i] = true;
            found = true;
            break;
          }
        }
        if (!found) return false;
      }
      return true;
    }
    if (b instanceof Map) {
      if (!(a instanceof Map) || b.size > a.size) return false;
      for (const [bk, bv] of b) {
        if (a.has(bk)) {
          if (!partialMatchInner(a.get(bk), bv, seenA, seenB)) return false;
        } else {
          let found = false;
          for (const [ak, av] of a) {
            if (partialMatchInner(ak, bk, seenA, seenB) && partialMatchInner(av, bv, seenA, seenB)) {
              found = true;
              break;
            }
          }
          if (!found) return false;
        }
      }
      return true;
    }
    const ra = a as Record<string, unknown>;
    const rb = b as Record<string, unknown>;
    const keys = Object.keys(rb);
    for (let i = 0; i < keys.length; i++) {
      const k = keys[i]!;
      if (!Object.hasOwn(ra, k)) return false;
      if (!partialMatchInner(ra[k], rb[k], seenA, seenB)) return false;
    }
    return true;
  } finally {
    seenA.pop();
    seenB.pop();
  }
}

export function isPartialDeepStrictEqual(a: unknown, b: unknown): boolean {
  return partialMatchInner(a, b, [], []);
}
