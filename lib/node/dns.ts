// `node:dns` overlay over `ferrits:internal/dns` and `ferrits:internal/dns/promises`.
// Keeps `lookup`, `ADDRCONFIG`, `V4MAPPED`, and `ALL` on the table binding,
// and layers all 24 DNS error codes, default result order, `getServers`/`setServers`,
// callback-style `resolve*`/`reverse`/`lookupService`, and `Resolver`.

import * as dp from "ferrits:internal/dns/promises";
import * as promisesMod from "./dns/promises.ts";

export * from "ferrits:internal/dns";
export {
  NODATA,
  FORMERR,
  SERVFAIL,
  NOTFOUND,
  NOTIMP,
  REFUSED,
  BADQUERY,
  BADNAME,
  BADFAMILY,
  BADRESP,
  CONNREFUSED,
  TIMEOUT,
  EOF,
  FILE,
  NOMEM,
  DESTRUCTION,
  BADSTR,
  BADFLAGS,
  NONAME,
  BADHINTS,
  NOTINITIALIZED,
  LOADIPHLPAPI,
  ADDRGETNETWORKPARAMS,
  CANCELLED,
  getDefaultResultOrder,
  setDefaultResultOrder,
} from "./dns/promises.ts";

export function getServers(): string[] {
  return dp.getServers();
}

export function setServers(servers: string[]): void {
  dp.setServers(servers);
}

function settle<T>(p: Promise<T>, cb: (err: Error | null, res?: T) => void): void {
  p.then(
    (res) => cb(null, res),
    (err) => cb(err instanceof Error ? err : new Error(String(err))),
  );
}

export function resolve(
  hostname: string,
  rrtypeOrCb: string | ((err: Error | null, records?: unknown) => void),
  maybeCb?: (err: Error | null, records?: unknown) => void,
): void {
  if (typeof rrtypeOrCb === "function") {
    settle(promisesMod.resolve(hostname, "A"), rrtypeOrCb);
  } else if (maybeCb) {
    settle(promisesMod.resolve(hostname, rrtypeOrCb), maybeCb);
  }
}

export function resolve4(hostname: string, cb: (err: Error | null, addresses?: string[]) => void): void {
  settle(dp.resolve4(hostname), cb);
}

export function resolve6(hostname: string, cb: (err: Error | null, addresses?: string[]) => void): void {
  settle(dp.resolve6(hostname), cb);
}

export function resolveAny(hostname: string, cb: (err: Error | null, records?: Record<string, unknown>[]) => void): void {
  settle(promisesMod.resolveAny(hostname), cb);
}

export function resolveCaa(hostname: string, cb: (err: Error | null, records?: Record<string, string | number>[]) => void): void {
  settle(promisesMod.resolveCaa(hostname), cb);
}

export function resolveCname(hostname: string, cb: (err: Error | null, addresses?: string[]) => void): void {
  settle(dp.resolveCname(hostname), cb);
}

export function resolveMx(hostname: string, cb: (err: Error | null, addresses?: unknown) => void): void {
  dp.resolveMx(hostname).then(
    (res) => cb(null, res),
    (err) => cb(err instanceof Error ? err : new Error(String(err))),
  );
}

export function resolveNaptr(hostname: string, cb: (err: Error | null, addresses?: unknown) => void): void {
  dp.resolveNaptr(hostname).then(
    (res) => cb(null, res),
    (err) => cb(err instanceof Error ? err : new Error(String(err))),
  );
}

export function resolveNs(hostname: string, cb: (err: Error | null, addresses?: string[]) => void): void {
  settle(dp.resolveNs(hostname), cb);
}

export function resolvePtr(hostname: string, cb: (err: Error | null, addresses?: string[]) => void): void {
  settle(dp.resolvePtr(hostname), cb);
}

export function resolveSoa(hostname: string, cb: (err: Error | null, address?: unknown) => void): void {
  settle(dp.resolveSoa(hostname), cb);
}

export function resolveSrv(hostname: string, cb: (err: Error | null, addresses?: unknown) => void): void {
  dp.resolveSrv(hostname).then(
    (res) => cb(null, res),
    (err) => cb(err instanceof Error ? err : new Error(String(err))),
  );
}

export function resolveTlsa(hostname: string, cb: (err: Error | null, records?: promisesMod.TlsaRecord[]) => void): void {
  settle(promisesMod.resolveTlsa(hostname), cb);
}

export function resolveTxt(hostname: string, cb: (err: Error | null, records?: string[][]) => void): void {
  settle(dp.resolveTxt(hostname), cb);
}

export function reverse(ip: string, cb: (err: Error | null, hostnames?: string[]) => void): void {
  settle(dp.reverse(ip), cb);
}

export function lookupService(
  address: string,
  port: number,
  cb: (err: Error | null, hostname?: string, service?: string) => void,
): void {
  dp.lookupService(address, port).then(
    (res) => cb(null, res.hostname, res.service),
    (err) => cb(err instanceof Error ? err : new Error(String(err))),
  );
}

export class Resolver {
  #inner = new promisesMod.Resolver();

  getServers(): string[] {
    return this.#inner.getServers();
  }

  setServers(servers: string[]): void {
    this.#inner.setServers(servers);
  }

  setLocalAddress(ipv4?: string, ipv6?: string): void {
    this.#inner.setLocalAddress(ipv4, ipv6);
  }

  cancel(): void {
    this.#inner.cancel();
  }

  resolve(
    hostname: string,
    rrtypeOrCb: string | ((err: Error | null, records?: unknown) => void),
    maybeCb?: (err: Error | null, records?: unknown) => void,
  ): void {
    if (typeof rrtypeOrCb === "function") settle(this.#inner.resolve(hostname, "A"), rrtypeOrCb);
    else if (maybeCb) settle(this.#inner.resolve(hostname, rrtypeOrCb), maybeCb);
  }

  resolve4(hostname: string, cb: (err: Error | null, addresses?: string[]) => void): void {
    settle(this.#inner.resolve4(hostname), cb);
  }

  resolve6(hostname: string, cb: (err: Error | null, addresses?: string[]) => void): void {
    settle(this.#inner.resolve6(hostname), cb);
  }

  resolveAny(hostname: string, cb: (err: Error | null, records?: Record<string, unknown>[]) => void): void {
    settle(this.#inner.resolveAny(hostname), cb);
  }

  resolveCaa(hostname: string, cb: (err: Error | null, records?: Record<string, string | number>[]) => void): void {
    settle(this.#inner.resolveCaa(hostname), cb);
  }

  resolveCname(hostname: string, cb: (err: Error | null, addresses?: string[]) => void): void {
    settle(this.#inner.resolveCname(hostname), cb);
  }

  resolveMx(hostname: string, cb: (err: Error | null, addresses?: unknown) => void): void {
    this.#inner.resolveMx(hostname).then(
      (res) => cb(null, res),
      (err) => cb(err instanceof Error ? err : new Error(String(err))),
    );
  }

  resolveNaptr(hostname: string, cb: (err: Error | null, addresses?: unknown) => void): void {
    this.#inner.resolveNaptr(hostname).then(
      (res) => cb(null, res),
      (err) => cb(err instanceof Error ? err : new Error(String(err))),
    );
  }

  resolveNs(hostname: string, cb: (err: Error | null, addresses?: string[]) => void): void {
    settle(this.#inner.resolveNs(hostname), cb);
  }

  resolvePtr(hostname: string, cb: (err: Error | null, addresses?: string[]) => void): void {
    settle(this.#inner.resolvePtr(hostname), cb);
  }

  resolveSoa(hostname: string, cb: (err: Error | null, address?: unknown) => void): void {
    settle(this.#inner.resolveSoa(hostname), cb);
  }

  resolveSrv(hostname: string, cb: (err: Error | null, addresses?: unknown) => void): void {
    this.#inner.resolveSrv(hostname).then(
      (res) => cb(null, res),
      (err) => cb(err instanceof Error ? err : new Error(String(err))),
    );
  }

  resolveTlsa(hostname: string, cb: (err: Error | null, records?: promisesMod.TlsaRecord[]) => void): void {
    settle(this.#inner.resolveTlsa(hostname), cb);
  }

  resolveTxt(hostname: string, cb: (err: Error | null, records?: string[][]) => void): void {
    settle(this.#inner.resolveTxt(hostname), cb);
  }

  reverse(ip: string, cb: (err: Error | null, hostnames?: string[]) => void): void {
    settle(this.#inner.reverse(ip), cb);
  }
}
