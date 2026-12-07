// WHATWG `URLPattern` global in pure TypeScript.

export interface URLPatternInit {
  protocol?: string;
  username?: string;
  password?: string;
  hostname?: string;
  port?: string;
  pathname?: string;
  search?: string;
  hash?: string;
  baseURL?: string;
}

export interface URLPatternOptions {
  ignoreCase?: boolean;
}

export interface URLPatternComponentResult {
  input: string;
  groups: Record<string, string | undefined>;
}

export interface URLPatternResult {
  inputs: (string | URLPatternInit)[];
  protocol: URLPatternComponentResult;
  username: URLPatternComponentResult;
  password: URLPatternComponentResult;
  hostname: URLPatternComponentResult;
  port: URLPatternComponentResult;
  pathname: URLPatternComponentResult;
  search: URLPatternComponentResult;
  hash: URLPatternComponentResult;
}

interface CompiledPart {
  pattern: string;
  regex: RegExp;
  groupNames: string[];
  hasRegExpGroups: boolean;
}

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function isIdentChar(ch: string): boolean {
  const c = ch.charCodeAt(0);
  return (
    (c >= 65 && c <= 90) ||
    (c >= 97 && c <= 122) ||
    (c >= 48 && c <= 57) ||
    c === 95 ||
    c === 36
  );
}

function compileComponent(
  pattern: string,
  delimiter: string,
  ignoreCase: boolean,
): CompiledPart {
  const groupNames: string[] = [];
  let hasRegExpGroups = false;
  let re = "^";
  let anonIdx = 0;
  let i = 0;
  const n = pattern.length;
  const segDefault = delimiter ? `[^${escapeRegExp(delimiter)}]+?` : ".+?";

  while (i < n) {
    const ch = pattern[i]!;
    if (ch === "\\" && i + 1 < n) {
      re += escapeRegExp(pattern[i + 1]!);
      i += 2;
      continue;
    }
    if (ch === "*") {
      groupNames.push(String(anonIdx++));
      re += "(.*)";
      i += 1;
      continue;
    }
    if (ch === ":") {
      let j = i + 1;
      while (j < n && isIdentChar(pattern[j]!)) j++;
      if (j > i + 1) {
        const name = pattern.slice(i + 1, j);
        let custom: string | null = null;
        if (j < n && pattern[j] === "(") {
          let depth = 1;
          let k = j + 1;
          while (k < n && depth > 0) {
            if (pattern[k] === "\\" && k + 1 < n) {
              k += 2;
              continue;
            }
            if (pattern[k] === "(") depth++;
            else if (pattern[k] === ")") depth--;
            k++;
          }
          custom = pattern.slice(j + 1, k - 1);
          hasRegExpGroups = true;
          j = k;
        }
        let mod = "";
        if (j < n && (pattern[j] === "?" || pattern[j] === "+" || pattern[j] === "*")) {
          mod = pattern[j]!;
          j++;
        }
        groupNames.push(name);
        const body = custom ?? segDefault;
        if (mod === "?") re += `(${body})?`;
        else if (mod === "+") re += `(${body}(?:${escapeRegExp(delimiter)}${body})*)`;
        else if (mod === "*") re += `(${body}(?:${escapeRegExp(delimiter)}${body})*)?`;
        else re += `(${body})`;
        i = j;
        continue;
      }
    }
    if (ch === "(") {
      let depth = 1;
      let k = i + 1;
      while (k < n && depth > 0) {
        if (pattern[k] === "\\" && k + 1 < n) {
          k += 2;
          continue;
        }
        if (pattern[k] === "(") depth++;
        else if (pattern[k] === ")") depth--;
        k++;
      }
      const inner = pattern.slice(i + 1, k - 1);
      hasRegExpGroups = true;
      groupNames.push(String(anonIdx++));
      let mod = "";
      if (k < n && (pattern[k] === "?" || pattern[k] === "+" || pattern[k] === "*")) {
        mod = pattern[k]!;
        k++;
      }
      re += `(${inner})${mod}`;
      i = k;
      continue;
    }
    if (ch === "{") {
      let k = i + 1;
      while (k < n && pattern[k] !== "}") {
        if (pattern[k] === "\\" && k + 1 < n) k += 2;
        else k++;
      }
      const inner = pattern.slice(i + 1, k);
      k = Math.min(k + 1, n);
      let mod = "";
      if (k < n && (pattern[k] === "?" || pattern[k] === "+" || pattern[k] === "*")) {
        mod = pattern[k]!;
        k++;
      }
      const sub = compileComponent(inner, delimiter, ignoreCase);
      for (const gn of sub.groupNames) groupNames.push(gn);
      if (sub.hasRegExpGroups) hasRegExpGroups = true;
      const rawInner = sub.regex.source.slice(1, -1);
      re += `(?:${rawInner})${mod}`;
      i = k;
      continue;
    }
    re += escapeRegExp(ch);
    i += 1;
  }

  re += "$";
  return {
    pattern,
    regex: new RegExp(re, ignoreCase ? "i" : ""),
    groupNames,
    hasRegExpGroups,
  };
}

function stripLeading(s: string, ch: string): string {
  return s.startsWith(ch) ? s.slice(1) : s;
}

function stripTrailing(s: string, ch: string): string {
  return s.endsWith(ch) ? s.slice(0, -1) : s;
}

function parseInputToParts(
  input: string | URLPatternInit | undefined,
  baseURL?: string,
): {
  protocol: string;
  username: string;
  password: string;
  hostname: string;
  port: string;
  pathname: string;
  search: string;
  hash: string;
} {
  if (input === undefined) {
    return {
      protocol: "*",
      username: "*",
      password: "*",
      hostname: "*",
      port: "*",
      pathname: "*",
      search: "*",
      hash: "*",
    };
  }
  if (typeof input === "string") {
    const raw = input;
    const hasScheme = /^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(raw);
    if (!hasScheme && !baseURL) {
      // Relative pattern string without baseURL: parse pathname/search/hash directly
      let rest = raw;
      let hash = "";
      let search = "";
      const hashIdx = rest.indexOf("#");
      if (hashIdx >= 0) {
        hash = rest.slice(hashIdx + 1);
        rest = rest.slice(0, hashIdx);
      }
      const qIdx = rest.indexOf("?");
      if (qIdx >= 0) {
        search = rest.slice(qIdx + 1);
        rest = rest.slice(0, qIdx);
      }
      return {
        protocol: "*",
        username: "*",
        password: "*",
        hostname: "*",
        port: "*",
        pathname: rest || "*",
        search: qIdx >= 0 ? search : "*",
        hash: hashIdx >= 0 ? hash : "*",
      };
    }
    // Parse pattern string preserving wildcard/param characters
    if (hasScheme) {
      const schemeEnd = raw.indexOf("://");
      const protocol = raw.slice(0, schemeEnd).toLowerCase();
      let rest = raw.slice(schemeEnd + 3);
      let hash = "*";
      const hashIdx = rest.indexOf("#");
      if (hashIdx >= 0) {
        hash = rest.slice(hashIdx + 1);
        rest = rest.slice(0, hashIdx);
      }
      let search = "*";
      const qIdx = rest.indexOf("?");
      if (qIdx >= 0) {
        search = rest.slice(qIdx + 1);
        rest = rest.slice(0, qIdx);
      }
      const slashIdx = rest.indexOf("/");
      const authority = slashIdx >= 0 ? rest.slice(0, slashIdx) : rest;
      const pathname = slashIdx >= 0 ? rest.slice(slashIdx) : "*";
      let username = "*";
      let password = "*";
      let hostport = authority;
      const atIdx = authority.lastIndexOf("@");
      if (atIdx >= 0) {
        const userinfo = authority.slice(0, atIdx);
        hostport = authority.slice(atIdx + 1);
        const colIdx = userinfo.indexOf(":");
        if (colIdx >= 0) {
          username = userinfo.slice(0, colIdx);
          password = userinfo.slice(colIdx + 1);
        } else {
          username = userinfo;
        }
      }
      let hostname = hostport;
      let port = "";
      const portMatch = /^(.*):(\d+|\*)$/.exec(hostport);
      if (portMatch && !hostport.endsWith("]")) {
        hostname = portMatch[1]!;
        port = portMatch[2]!;
      }
      return { protocol, username, password, hostname, port, pathname, search, hash };
    }
    const base = new URL(baseURL!);
    let rest = raw;
    let hash = "*";
    const hashIdx = rest.indexOf("#");
    if (hashIdx >= 0) {
      hash = rest.slice(hashIdx + 1);
      rest = rest.slice(0, hashIdx);
    }
    let search = "*";
    const qIdx = rest.indexOf("?");
    if (qIdx >= 0) {
      search = rest.slice(qIdx + 1);
      rest = rest.slice(0, qIdx);
    }
    const pathname = rest.startsWith("/") ? rest : (base.pathname.replace(/[^/]*$/, "") + rest);
    return {
      protocol: stripTrailing(base.protocol, ":"),
      username: "*",
      password: "*",
      hostname: base.hostname,
      port: base.port,
      pathname,
      search,
      hash,
    };
  }
  const init = input;
  const effBase = init.baseURL ?? baseURL;
  const base = effBase ? new URL(effBase) : null;
  const protocol = init.protocol !== undefined
    ? stripTrailing(init.protocol, ":")
    : (base ? stripTrailing(base.protocol, ":") : "*");
  const username = init.username ?? "*";
  const password = init.password ?? "*";
  const hostname = init.hostname ?? (base && init.protocol === undefined ? base.hostname : "*");
  const port = init.port ?? (base && init.protocol === undefined && init.hostname === undefined ? base.port : "*");
  const pathname = init.pathname ?? (base && init.protocol === undefined && init.hostname === undefined && init.port === undefined ? base.pathname : "*");
  const search = init.search !== undefined ? stripLeading(init.search, "?") : "*";
  const hash = init.hash !== undefined ? stripLeading(init.hash, "#") : "*";
  return { protocol, username, password, hostname, port, pathname, search, hash };
}

function matchPart(compiled: CompiledPart, value: string): URLPatternComponentResult | null {
  const m = compiled.regex.exec(value);
  if (!m) return null;
  const groups: Record<string, string | undefined> = {};
  for (let i = 0; i < compiled.groupNames.length; i++) {
    groups[compiled.groupNames[i]!] = m[i + 1];
  }
  return { input: value, groups };
}

export class URLPattern {
  get [Symbol.toStringTag](): string {
    return "URLPattern";
  }

  readonly #protocol: CompiledPart;
  readonly #username: CompiledPart;
  readonly #password: CompiledPart;
  readonly #hostname: CompiledPart;
  readonly #port: CompiledPart;
  readonly #pathname: CompiledPart;
  readonly #search: CompiledPart;
  readonly #hash: CompiledPart;
  readonly #hasRegExpGroups: boolean;

  constructor(
    input?: string | URLPatternInit,
    baseURLOrOptions?: string | URLPatternOptions,
    maybeOptions?: URLPatternOptions,
  ) {
    let baseURL: string | undefined;
    let options: URLPatternOptions | undefined;
    if (typeof baseURLOrOptions === "string") {
      baseURL = baseURLOrOptions;
      options = maybeOptions;
    } else {
      options = baseURLOrOptions;
    }
    const ignoreCase = options?.ignoreCase === true;
    const parts = parseInputToParts(input, baseURL);
    this.#protocol = compileComponent(parts.protocol, "", true);
    this.#username = compileComponent(parts.username, "", false);
    this.#password = compileComponent(parts.password, "", false);
    this.#hostname = compileComponent(parts.hostname, ".", true);
    this.#port = compileComponent(parts.port, "", false);
    this.#pathname = compileComponent(parts.pathname, "/", ignoreCase);
    this.#search = compileComponent(parts.search, "", ignoreCase);
    this.#hash = compileComponent(parts.hash, "", ignoreCase);
    this.#hasRegExpGroups =
      this.#protocol.hasRegExpGroups ||
      this.#username.hasRegExpGroups ||
      this.#password.hasRegExpGroups ||
      this.#hostname.hasRegExpGroups ||
      this.#port.hasRegExpGroups ||
      this.#pathname.hasRegExpGroups ||
      this.#search.hasRegExpGroups ||
      this.#hash.hasRegExpGroups;
  }

  get protocol(): string { return this.#protocol.pattern; }
  get username(): string { return this.#username.pattern; }
  get password(): string { return this.#password.pattern; }
  get hostname(): string { return this.#hostname.pattern; }
  get port(): string { return this.#port.pattern; }
  get pathname(): string { return this.#pathname.pattern; }
  get search(): string { return this.#search.pattern; }
  get hash(): string { return this.#hash.pattern; }
  get hasRegExpGroups(): boolean { return this.#hasRegExpGroups; }

  test(input?: string | URLPatternInit, baseURL?: string): boolean {
    return this.exec(input, baseURL) !== null;
  }

  exec(input?: string | URLPatternInit, baseURL?: string): URLPatternResult | null {
    const inputs: (string | URLPatternInit)[] = [];
    if (input !== undefined) inputs.push(input);
    if (baseURL !== undefined) inputs.push(baseURL);

    let protocol = "";
    let username = "";
    let password = "";
    let hostname = "";
    let port = "";
    let pathname = "";
    let search = "";
    let hash = "";

    if (typeof input === "string") {
      try {
        const u = baseURL !== undefined ? new URL(input, baseURL) : new URL(input);
        protocol = stripTrailing(u.protocol, ":");
        username = u.username;
        password = u.password;
        hostname = u.hostname;
        port = u.port;
        pathname = u.pathname;
        search = stripLeading(u.search, "?");
        hash = stripLeading(u.hash, "#");
      } catch {
        return null;
      }
    } else if (input !== undefined) {
      const effBase = input.baseURL ?? baseURL;
      const base = effBase ? new URL(effBase) : null;
      protocol = input.protocol !== undefined ? stripTrailing(input.protocol, ":") : (base ? stripTrailing(base.protocol, ":") : "");
      username = input.username ?? (base ? base.username : "");
      password = input.password ?? (base ? base.password : "");
      hostname = input.hostname ?? (base ? base.hostname : "");
      port = input.port ?? (base ? base.port : "");
      pathname = input.pathname ?? (base ? base.pathname : "");
      search = input.search !== undefined ? stripLeading(input.search, "?") : (base ? stripLeading(base.search, "?") : "");
      hash = input.hash !== undefined ? stripLeading(input.hash, "#") : (base ? stripLeading(base.hash, "#") : "");
    }

    const rProtocol = matchPart(this.#protocol, protocol);
    if (!rProtocol) return null;
    const rUsername = matchPart(this.#username, username);
    if (!rUsername) return null;
    const rPassword = matchPart(this.#password, password);
    if (!rPassword) return null;
    const rHostname = matchPart(this.#hostname, hostname);
    if (!rHostname) return null;
    const rPort = matchPart(this.#port, port);
    if (!rPort) return null;
    const rPathname = matchPart(this.#pathname, pathname);
    if (!rPathname) return null;
    const rSearch = matchPart(this.#search, search);
    if (!rSearch) return null;
    const rHash = matchPart(this.#hash, hash);
    if (!rHash) return null;

    return {
      inputs,
      protocol: rProtocol,
      username: rUsername,
      password: rPassword,
      hostname: rHostname,
      port: rPort,
      pathname: rPathname,
      search: rSearch,
      hash: rHash,
    };
  }
}
