// `node:dns/promises` overlay: shapes CAA records dynamically, exports all
// standard DNS error codes, default result ordering, `resolve`/`resolveAny`,
// and the `Resolver` class.

import * as binding from "ferrits:internal/dns/promises";
import { invalidArgValue } from "../internal/errors.ts";

export * from "ferrits:internal/dns/promises";

export const NODATA = "ENODATA";
export const FORMERR = "EFORMERR";
export const SERVFAIL = "ESERVFAIL";
export const NOTFOUND = "ENOTFOUND";
export const NOTIMP = "ENOTIMP";
export const REFUSED = "EREFUSED";
export const BADQUERY = "EBADQUERY";
export const BADNAME = "EBADNAME";
export const BADFAMILY = "EBADFAMILY";
export const BADRESP = "EBADRESP";
export const CONNREFUSED = "ECONNREFUSED";
export const TIMEOUT = "ETIMEOUT";
export const EOF = "EOF";
export const FILE = "EFILE";
export const NOMEM = "ENOMEM";
export const DESTRUCTION = "EDESTRUCTION";
export const BADSTR = "EBADSTR";
export const BADFLAGS = "EBADFLAGS";
export const NONAME = "ENONAME";
export const BADHINTS = "EBADHINTS";
export const NOTINITIALIZED = "ENOTINITIALIZED";
export const LOADIPHLPAPI = "ELOADIPHLPAPI";
export const ADDRGETNETWORKPARAMS = "EADDRGETNETWORKPARAMS";
export const CANCELLED = "ECANCELLED";

let defaultResultOrder: "verbatim" | "ipv4first" | "ipv6first" = "verbatim";

export function getDefaultResultOrder(): "verbatim" | "ipv4first" | "ipv6first" {
  return defaultResultOrder;
}

export function setDefaultResultOrder(order: string): void {
  if (order !== "verbatim" && order !== "ipv4first" && order !== "ipv6first") {
    throw invalidArgValue("order", order, "must be one of: 'verbatim', 'ipv4first', 'ipv6first'");
  }
  defaultResultOrder = order;
}

export async function resolveCaa(hostname: string): Promise<Record<string, string | number>[]> {
  const raw = await binding._resolveCaa(hostname);
  const out: Record<string, string | number>[] = [];
  for (let i = 0; i < raw.length; i++) {
    const r = raw[i]!;
    const rec: Record<string, string | number> = { critical: r.critical, type: "CAA" };
    rec[r.tag] = r.value;
    out.push(rec);
  }
  return out;
}

export interface TlsaRecord {
  certUsage: number;
  selector: number;
  match: number;
  data: ArrayBuffer;
}

export async function resolveTlsa(_hostname: string): Promise<TlsaRecord[]> {
  return [];
}

export async function resolve(hostname: string, rrtype: string = "A"): Promise<unknown> {
  switch (rrtype) {
    case "A":
      return binding.resolve4(hostname);
    case "AAAA":
      return binding.resolve6(hostname);
    case "CAA":
      return resolveCaa(hostname);
    case "CNAME":
      return binding.resolveCname(hostname);
    case "MX":
      return binding.resolveMx(hostname);
    case "NAPTR":
      return binding.resolveNaptr(hostname);
    case "NS":
      return binding.resolveNs(hostname);
    case "PTR":
      return binding.resolvePtr(hostname);
    case "SOA":
      return binding.resolveSoa(hostname);
    case "SRV":
      return binding.resolveSrv(hostname);
    case "TLSA":
      return resolveTlsa(hostname);
    case "TXT":
      return binding.resolveTxt(hostname);
    case "ANY":
      return resolveAny(hostname);
    default:
      throw invalidArgValue("rrtype", rrtype);
  }
}

export async function resolveAny(hostname: string): Promise<Record<string, unknown>[]> {
  const out: Record<string, unknown>[] = [];
  try {
    const a4 = await binding.resolve4(hostname);
    for (const address of a4) out.push({ type: "A", address, ttl: 0 });
  } catch { /* ignore absent record type */ }
  try {
    const a6 = await binding.resolve6(hostname);
    for (const address of a6) out.push({ type: "AAAA", address, ttl: 0 });
  } catch { /* ignore */ }
  try {
    const cn = await binding.resolveCname(hostname);
    for (const value of cn) out.push({ type: "CNAME", value });
  } catch { /* ignore */ }
  try {
    const ns = await binding.resolveNs(hostname);
    for (const value of ns) out.push({ type: "NS", value });
  } catch { /* ignore */ }
  try {
    const mx = await binding.resolveMx(hostname);
    for (const r of mx) out.push({ type: "MX", exchange: r.exchange, priority: r.priority });
  } catch { /* ignore */ }
  try {
    const txt = await binding.resolveTxt(hostname);
    for (const entries of txt) out.push({ type: "TXT", entries });
  } catch { /* ignore */ }
  return out;
}

export class Resolver {
  #servers: string[] | null = null;
  #cancelled = false;

  getServers(): string[] {
    return this.#servers ? this.#servers.slice() : binding.getServers();
  }

  setServers(servers: string[]): void {
    this.#servers = servers.slice();
    binding.setServers(this.#servers);
  }

  setLocalAddress(_ipv4?: string, _ipv6?: string): void {}

  cancel(): void {
    this.#cancelled = true;
  }

  #checkCancelled(): void {
    if (this.#cancelled) {
      const err = new Error("queryA ECANCELLED") as NodeJS.ErrnoException;
      err.code = CANCELLED;
      throw err;
    }
  }

  async resolve(hostname: string, rrtype: string = "A"): Promise<unknown> {
    this.#checkCancelled();
    return resolve(hostname, rrtype);
  }

  async resolve4(hostname: string): Promise<string[]> {
    this.#checkCancelled();
    return binding.resolve4(hostname);
  }

  async resolve6(hostname: string): Promise<string[]> {
    this.#checkCancelled();
    return binding.resolve6(hostname);
  }

  async resolveAny(hostname: string): Promise<Record<string, unknown>[]> {
    this.#checkCancelled();
    return resolveAny(hostname);
  }

  async resolveCaa(hostname: string): Promise<Record<string, string | number>[]> {
    this.#checkCancelled();
    return resolveCaa(hostname);
  }

  async resolveCname(hostname: string): Promise<string[]> {
    this.#checkCancelled();
    return binding.resolveCname(hostname);
  }

  async resolveMx(hostname: string): Promise<Awaited<ReturnType<typeof binding.resolveMx>>> {
    this.#checkCancelled();
    return binding.resolveMx(hostname);
  }

  async resolveNaptr(hostname: string): Promise<Awaited<ReturnType<typeof binding.resolveNaptr>>> {
    this.#checkCancelled();
    return binding.resolveNaptr(hostname);
  }

  async resolveNs(hostname: string): Promise<string[]> {
    this.#checkCancelled();
    return binding.resolveNs(hostname);
  }

  async resolvePtr(hostname: string): Promise<string[]> {
    this.#checkCancelled();
    return binding.resolvePtr(hostname);
  }

  async resolveSoa(hostname: string): Promise<Awaited<ReturnType<typeof binding.resolveSoa>>> {
    this.#checkCancelled();
    return binding.resolveSoa(hostname);
  }

  async resolveSrv(hostname: string): Promise<Awaited<ReturnType<typeof binding.resolveSrv>>> {
    this.#checkCancelled();
    return binding.resolveSrv(hostname);
  }

  async resolveTlsa(hostname: string): Promise<TlsaRecord[]> {
    this.#checkCancelled();
    return resolveTlsa(hostname);
  }

  async resolveTxt(hostname: string): Promise<string[][]> {
    this.#checkCancelled();
    return binding.resolveTxt(hostname);
  }

  async reverse(ip: string): Promise<string[]> {
    this.#checkCancelled();
    return binding.reverse(ip);
  }
}
