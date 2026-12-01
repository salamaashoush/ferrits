// `node:util`: the table under `tsllvm:internal/util`, plus the utilities
// written in TypeScript over it.

import { NodeTypeError } from "./internal/errors.ts";

export * from "tsllvm:internal/util";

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
  const fn = (msg: string, ...params: any[]): void => {
    if (!enabled) return;
    const text = formatDebug(msg, params);
    process.stderr.write(`${upper} ${process.pid}: ${text}\n`);
  };
  const logger = Object.assign(fn, { enabled });
  if (cb) cb(logger);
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
