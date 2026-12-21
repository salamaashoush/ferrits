// `node:url` overlay over `ferrits:internal/url`.
// Provides the legacy `Url` class and helpers (`parse`, `format`, `resolve`,
// `resolveObject`, `urlToHttpOptions`, `fileURLToPathBuffer`, `domainToASCII`,
// `domainToUnicode`) and re-exports `URLPattern`.

import * as binding from "ferrits:internal/url";
import * as qs from "./querystring.ts";
import { URLPattern } from "../global/urlpattern.ts";
import type { URLPatternInit, URLPatternResult } from "../global/urlpattern.ts";
import { NodeTypeError } from "./internal/errors.ts";

export * from "ferrits:internal/url";
export { URLPattern };

export interface URLPatternListResult extends URLPatternResult {
  pattern: URLPattern;
}

export class URLPatternList {
  readonly [Symbol.toStringTag] = "URLPatternList";
  private readonly _patterns: URLPattern[];

  constructor(patterns: Iterable<URLPattern>) {
    if (patterns === null || patterns === undefined || typeof (patterns as any)[Symbol.iterator] !== "function") {
      throw new NodeTypeError("ERR_INVALID_ARG_TYPE", 'The "patterns" argument must be an iterable of URLPattern instances');
    }
    const list: URLPattern[] = [];
    let idx = 0;
    for (const p of patterns) {
      if (!(p instanceof URLPattern)) {
        throw new NodeTypeError(
          "ERR_INVALID_ARG_TYPE",
          `The "patterns[${idx}]" argument must be an instance of URLPattern`,
        );
      }
      list.push(p);
      idx++;
    }
    this._patterns = list;
  }

  test(input?: string | URLPatternInit, baseURL?: string): boolean {
    for (let i = 0; i < this._patterns.length; i++) {
      if (this._patterns[i]!.test(input, baseURL)) return true;
    }
    return false;
  }

  exec(input?: string | URLPatternInit, baseURL?: string): URLPatternListResult | null {
    for (let i = 0; i < this._patterns.length; i++) {
      const p = this._patterns[i]!;
      const res = p.exec(input, baseURL);
      if (res !== null) {
        return { ...res, pattern: p };
      }
    }
    return null;
  }
}

export interface URLFormatOptions {
  auth?: boolean | undefined;
  fragment?: boolean | undefined;
  search?: boolean | undefined;
  unicode?: boolean | undefined;
}

export interface UrlObject {
  auth?: string | null | undefined;
  hash?: string | null | undefined;
  host?: string | null | undefined;
  hostname?: string | null | undefined;
  href?: string | null | undefined;
  pathname?: string | null | undefined;
  protocol?: string | null | undefined;
  search?: string | null | undefined;
  slashes?: boolean | null | undefined;
  port?: string | number | null | undefined;
  query?: string | Record<string, unknown> | null | undefined;
}

export interface HttpUrlOptions {
  protocol: string;
  hostname: string;
  hash: string;
  search: string;
  pathname: string;
  path: string;
  href: string;
  port?: number;
  auth?: string;
}

const SLASHED_SCHEMES = new Set<string>([
  "http:", "https:", "ftp:", "gopher:", "file:", "ws:", "wss:",
]);

// Decode a single `xn--` IDNA label into Unicode code points.
function decodeIdnaLabel(encoded: string): string {
  const dash = encoded.lastIndexOf("-");
  const codes: number[] = [];
  if (dash > 0) {
    for (let i = 0; i < dash; i++) {
      const ch = encoded.charCodeAt(i);
      if (ch >= 0x80) return "xn--" + encoded;
      codes.push(ch);
    }
  }
  let n = 128;
  let idx = 0;
  let bias = 72;
  let pos = dash > 0 ? dash + 1 : 0;
  const len = encoded.length;
  while (pos < len) {
    const startIdx = idx;
    let w = 1;
    for (let k = 36; ; k += 36) {
      if (pos >= len) return "xn--" + encoded;
      const c = encoded.charCodeAt(pos++);
      let digit = 36;
      if (c >= 48 && c <= 57) digit = c - 48 + 26;
      else if (c >= 65 && c <= 90) digit = c - 65;
      else if (c >= 97 && c <= 122) digit = c - 97;
      if (digit >= 36) return "xn--" + encoded;
      idx += digit * w;
      const thresh = k <= bias ? 1 : k >= bias + 26 ? 26 : k - bias;
      if (digit < thresh) break;
      w *= 36 - thresh;
    }
    const count = codes.length + 1;
    let delta = startIdx === 0 ? Math.floor((idx - startIdx) / 700) : (idx - startIdx) >> 1;
    delta += Math.floor(delta / count);
    let step = 0;
    while (delta > 455) {
      delta = Math.floor(delta / 35);
      step += 36;
    }
    bias = step + Math.floor((36 * delta) / (delta + 38));
    n += Math.floor(idx / count);
    idx %= count;
    if (n > 0x10ffff) return "xn--" + encoded;
    codes.splice(idx, 0, n);
    idx++;
  }
  return String.fromCodePoint(...codes);
}

export function domainToASCII(domain: string): string {
  const text = String(domain);
  if (text.length === 0) return "";
  try {
    const u = new URL("http://" + text);
    return u.hostname;
  } catch {
    return "";
  }
}

export function domainToUnicode(domain: string): string {
  const ascii = domainToASCII(domain);
  if (ascii.length === 0) return "";
  const parts = ascii.split(".");
  for (let i = 0; i < parts.length; i++) {
    const seg = parts[i]!;
    if (seg.startsWith("xn--")) {
      parts[i] = decodeIdnaLabel(seg.slice(4));
    }
  }
  return parts.join(".");
}

export function fileURLToPathBuffer(path: string | URL): Buffer {
  const s = typeof path === "string" ? binding.fileURLToPath(path) : binding.fileURLToPath(path);
  return Buffer.from(s);
}

export function urlToHttpOptions(url: URL): HttpUrlOptions {
  let host = url.hostname;
  if (host.startsWith("[") && host.endsWith("]")) {
    host = host.slice(1, -1);
  }
  const opts: HttpUrlOptions = {
    protocol: url.protocol,
    hostname: host,
    hash: url.hash,
    search: url.search,
    pathname: url.pathname,
    path: `${url.pathname}${url.search}`,
    href: url.href,
  };
  if (url.port !== "") {
    opts.port = Number(url.port);
  }
  if (url.username || url.password) {
    opts.auth = `${decodeURIComponent(url.username)}:${decodeURIComponent(url.password)}`;
  }
  return opts;
}

function normalizeSegments(rawPath: string): string {
  const leading = rawPath.startsWith("/");
  const trailing = rawPath.endsWith("/") && rawPath.length > 1;
  const rawParts = rawPath.split("/");
  const stack: string[] = [];
  for (let i = 0; i < rawParts.length; i++) {
    const seg = rawParts[i]!;
    if (seg === "" || seg === ".") continue;
    if (seg === "..") {
      if (stack.length > 0 && stack[stack.length - 1] !== "..") {
        stack.pop();
      } else if (!leading) {
        stack.push("..");
      }
    } else {
      stack.push(seg);
    }
  }
  let out = (leading ? "/" : "") + stack.join("/");
  if (trailing && !out.endsWith("/")) out += "/";
  return out || (leading ? "/" : "");
}

export class Url {
  protocol: string | null = null;
  slashes: boolean | null = null;
  auth: string | null = null;
  host: string | null = null;
  port: string | null = null;
  hostname: string | null = null;
  hash: string | null = null;
  search: string | null = null;
  query: string | Record<string, unknown> | null = null;
  pathname: string | null = null;
  path: string | null = null;
  href = "";

  parse(url: string, parseQueryString = false, slashesDenoteHost = false): this {
    if (typeof url !== "string") {
      throw new TypeError("The \"url\" argument must be of type string");
    }
    let rest = url.trim();
    const hashAt = rest.indexOf("#");
    if (hashAt >= 0) {
      this.hash = rest.slice(hashAt);
      rest = rest.slice(0, hashAt);
    }
    const queryAt = rest.indexOf("?");
    if (queryAt >= 0) {
      this.search = rest.slice(queryAt);
      const rawQ = this.search.slice(1);
      this.query = parseQueryString ? qs.parse(rawQ) : rawQ;
      rest = rest.slice(0, queryAt);
    } else if (parseQueryString) {
      this.query = {};
    }

    const schemeMatch = /^([a-zA-Z][a-zA-Z0-9+.-]*):/.exec(rest);
    if (schemeMatch) {
      this.protocol = schemeMatch[1]!.toLowerCase() + ":";
      rest = rest.slice(schemeMatch[0]!.length);
    }

    const hasSlashes = rest.startsWith("//");
    const wantHost = hasSlashes && (this.protocol !== null || slashesDenoteHost);
    if (hasSlashes && (this.protocol !== null || slashesDenoteHost)) {
      this.slashes = true;
      rest = rest.slice(2);
    } else if (this.protocol !== null && SLASHED_SCHEMES.has(this.protocol) && rest.startsWith("//")) {
      this.slashes = true;
      rest = rest.slice(2);
    }

    if (wantHost) {
      let slashAt = rest.indexOf("/");
      let authority = slashAt >= 0 ? rest.slice(0, slashAt) : rest;
      rest = slashAt >= 0 ? rest.slice(slashAt) : "";
      const atIdx = authority.lastIndexOf("@");
      if (atIdx >= 0) {
        this.auth = decodeURIComponent(authority.slice(0, atIdx));
        authority = authority.slice(atIdx + 1);
      }
      this.host = authority.toLowerCase();
      this.parseHost();
      if (rest === "" && this.protocol !== null && SLASHED_SCHEMES.has(this.protocol)) {
        rest = "/";
      }
    }

    this.pathname = rest.length > 0 ? rest : null;
    if (this.pathname !== null || this.search !== null) {
      this.path = (this.pathname ?? "") + (this.search ?? "");
    }
    this.href = this.format();
    return this;
  }

  parseHost(): void {
    const host = this.host ?? "";
    if (host.startsWith("[")) {
      const close = host.indexOf("]");
      if (close > 0) {
        this.hostname = host.slice(1, close);
        const after = host.slice(close + 1);
        if (after.startsWith(":")) {
          this.port = after.slice(1);
        }
        return;
      }
    }
    const colon = host.lastIndexOf(":");
    if (colon >= 0 && /^\d+$/.test(host.slice(colon + 1))) {
      this.port = host.slice(colon + 1);
      this.hostname = host.slice(0, colon);
    } else {
      this.hostname = host;
    }
  }

  format(): string {
    let proto = this.protocol ?? "";
    if (proto && !proto.endsWith(":")) proto += ":";
    const slashed = this.slashes === true || SLASHED_SCHEMES.has(proto);
    let authority = "";
    if (this.auth) {
      authority += encodeURIComponent(this.auth).replace(/%3A/gi, ":") + "@";
    }
    if (this.host !== null && this.host !== undefined) {
      authority += this.host;
    } else if (this.hostname !== null && this.hostname !== undefined) {
      const h = this.hostname.includes(":") && !this.hostname.startsWith("[")
        ? `[${this.hostname}]`
        : this.hostname;
      authority += h;
      if (this.port !== null && this.port !== undefined && String(this.port) !== "") {
        authority += ":" + String(this.port);
      }
    }
    let pathname = this.pathname ?? "";
    if (slashed && authority.length > 0 && pathname.length > 0 && !pathname.startsWith("/")) {
      pathname = "/" + pathname;
    }
    let search = this.search ?? "";
    if (!search && this.query !== null && this.query !== undefined) {
      if (typeof this.query === "string") {
        search = this.query.length > 0 ? "?" + this.query : "";
      } else {
        const s = qs.stringify(this.query);
        if (s.length > 0) search = "?" + s;
      }
    }
    if (search && !search.startsWith("?")) search = "?" + search;
    let hash = this.hash ?? "";
    if (hash && !hash.startsWith("#")) hash = "#" + hash;
    const prefix = proto + (slashed && (proto || authority) ? "//" : "") + authority;
    return prefix + pathname + search + hash;
  }

  resolve(relative: string): string {
    return this.resolveObject(parse(relative, false, true)).format();
  }

  resolveObject(relative: string | Url): Url {
    const rel = typeof relative === "string" ? parse(relative, false, true) : relative;
    const out = new Url();
    out.protocol = this.protocol;
    out.slashes = this.slashes;
    out.auth = this.auth;
    out.host = this.host;
    out.port = this.port;
    out.hostname = this.hostname;
    out.pathname = this.pathname;
    out.search = this.search;
    out.query = this.query;
    out.hash = this.hash;

    if (rel.protocol && rel.protocol !== this.protocol) {
      out.protocol = rel.protocol;
      out.slashes = rel.slashes;
      out.auth = rel.auth;
      out.host = rel.host;
      out.port = rel.port;
      out.hostname = rel.hostname;
      out.pathname = rel.pathname;
      out.search = rel.search;
      out.query = rel.query;
      out.hash = rel.hash;
    } else if (rel.host !== null) {
      out.slashes = rel.slashes;
      out.auth = rel.auth;
      out.host = rel.host;
      out.port = rel.port;
      out.hostname = rel.hostname;
      out.pathname = rel.pathname;
      out.search = rel.search;
      out.query = rel.query;
      out.hash = rel.hash;
    } else if (rel.pathname) {
      if (rel.pathname.startsWith("/")) {
        out.pathname = normalizeSegments(rel.pathname);
      } else {
        const basePath = this.pathname ?? "/";
        const lastSlash = basePath.lastIndexOf("/");
        const dir = lastSlash >= 0 ? basePath.slice(0, lastSlash + 1) : "";
        out.pathname = normalizeSegments(dir + rel.pathname);
      }
      out.search = rel.search;
      out.query = rel.query;
      out.hash = rel.hash;
    } else if (rel.search !== null) {
      out.search = rel.search;
      out.query = rel.query;
      out.hash = rel.hash;
    } else if (rel.hash !== null) {
      out.hash = rel.hash;
    }

    if (out.pathname !== null || out.search !== null) {
      out.path = (out.pathname ?? "") + (out.search ?? "");
    } else {
      out.path = null;
    }
    out.href = out.format();
    return out;
  }
}

export function parse(urlStr: string, parseQueryString = false, slashesDenoteHost = false): Url {
  return new Url().parse(urlStr, parseQueryString, slashesDenoteHost);
}

export function format(urlObject: string | URL | Url | UrlObject, options?: URLFormatOptions): string {
  if (typeof urlObject === "string") {
    return parse(urlObject).format();
  }
  if (urlObject instanceof URL) {
    const auth = options?.auth !== false;
    const fragment = options?.fragment !== false;
    const search = options?.search !== false;
    const unicode = options?.unicode === true;
    const copy = new URL(urlObject.href);
    if (!auth) {
      copy.username = "";
      copy.password = "";
    }
    if (!search) copy.search = "";
    if (!fragment) copy.hash = "";
    let href = copy.href;
    if (unicode && copy.hostname.includes("xn--")) {
      const uni = domainToUnicode(copy.hostname);
      href = href.replace(copy.hostname, uni);
    }
    return href;
  }
  if (urlObject instanceof Url) {
    return urlObject.format();
  }
  const u = new Url();
  if (urlObject.protocol !== undefined) u.protocol = urlObject.protocol;
  if (urlObject.slashes !== undefined) u.slashes = urlObject.slashes;
  if (urlObject.auth !== undefined) u.auth = urlObject.auth;
  if (urlObject.host !== undefined) u.host = urlObject.host;
  if (urlObject.port !== undefined) u.port = urlObject.port === null ? null : String(urlObject.port);
  if (urlObject.hostname !== undefined) u.hostname = urlObject.hostname;
  if (urlObject.hash !== undefined) u.hash = urlObject.hash;
  if (urlObject.search !== undefined) u.search = urlObject.search;
  if (urlObject.query !== undefined) u.query = urlObject.query;
  if (urlObject.pathname !== undefined) u.pathname = urlObject.pathname;
  return u.format();
}

export function resolve(from: string, to: string): string {
  return parse(from, false, true).resolve(to);
}

export function resolveObject(source: string | Url, relative: string | Url): Url {
  const base = typeof source === "string" ? parse(source, false, true) : source;
  return base.resolveObject(relative);
}
