// `node:https`, which is node's `https.js`: `http`'s server over a
// `tls.Server`, and `http`'s agent connecting through `tls.connect`.
// `serve` is this compiler's own, the handler-shaped server, and is the
// table's under `ferrits:internal/https` over the context node's
// `createSecureContext` made.
import * as tls from "./tls.ts";
import type { Socket } from "./net.ts";
import { invalidArgType } from "./internal/errors.ts";
import { Agent as HttpAgent } from "./internal/http/agent.ts";
import type { AgentOptions as HttpAgentOptions } from "./internal/http/agent.ts";
import { ClientRequest, urlToHttpOptions } from "./internal/http/client.ts";
import type { RequestOptions as HttpRequestOptions } from "./internal/http/client.ts";
import type { IncomingMessage } from "./internal/http/incoming.ts";
import { HttpServerCore, storeHTTPOptions } from "./internal/http/server.ts";
import type { RequestListener, ServerOptions as HttpServerOptions } from "./internal/http/server.ts";

import { serve as serveOver } from "ferrits:internal/https";

// This compiler's handler-shaped server with node's context: the record layer
// is the server half of what `createSecureContext` holds.
export function serve(
  port: number,
  handler: (req: Request) => Response | Promise<Response>,
  host: string,
  context: tls.SecureContext,
): ReturnType<typeof serveOver> {
  return serveOver(port, handler, host, context._native(true, ""));
}

export interface ServerOptions extends HttpServerOptions, tls.TlsOptions {}

export interface RequestOptions extends HttpRequestOptions {}

export interface AgentOptions extends HttpAgentOptions {
  maxCachedSessions?: number | undefined;
  ca?: string | Buffer | Array<string | Buffer> | undefined;
  cert?: string | Buffer | Array<string | Buffer> | undefined;
  key?: string | Buffer | Array<string | Buffer> | undefined;
  ciphers?: string | undefined;
  rejectUnauthorized?: boolean | undefined;
  servername?: string | undefined;
  checkServerIdentity?: ((hostname: string, cert: tls.PeerCertificate) => Error | undefined) | undefined;
  minVersion?: tls.SecureVersion | undefined;
  maxVersion?: tls.SecureVersion | undefined;
  secureContext?: tls.SecureContext | undefined;
}

export class Server extends tls.Server {
  timeout!: number;
  maxHeadersCount!: number | null;
  maxRequestsPerSocket!: number;
  httpAllowHalfOpen!: boolean;
  maxHeaderSize!: number | undefined;
  insecureHTTPParser!: boolean | undefined;
  requestTimeout!: number;
  headersTimeout!: number;
  keepAliveTimeout!: number;
  keepAliveTimeoutBuffer!: number;
  connectionsCheckingInterval!: number;
  requireHostHeader!: boolean;
  joinDuplicateHeaders!: boolean | undefined;
  rejectNonStandardBodyWrites!: boolean;
  shouldUpgradeCallback!: (request: IncomingMessage) => boolean;
  #http: HttpServerCore;

  constructor(requestListener?: RequestListener);
  constructor(options: ServerOptions, requestListener?: RequestListener);
  constructor(options?: ServerOptions | RequestListener, requestListener?: RequestListener) {
    let o: ServerOptions = {};
    if (typeof options === "function") requestListener = options;
    else if (options != null) o = options;
    super(o);
    // node's `{ noDelay: true, ALPNProtocols: ["http/1.1"], ...opts }`, as
    // the two settings the TLS server reads at each connection.
    if (o.noDelay === undefined) this.noDelay = true;
    if (!o.ALPNProtocols) this.ALPNProtocols = ["http/1.1"];
    storeHTTPOptions(this, this, o);
    this.#http = new HttpServerCore(this, this, o);
    this.on("secureConnection", (socket) => this.#http.connectionListener(socket));
    if (requestListener) this.on("request", requestListener);
    this.on("tlsClientError", (err, conn) => {
      if (!this.emit("clientError", err, conn)) conn.destroy(err);
    });
  }

  override setTimeout(msecs?: number, callback?: () => void): this {
    this.timeout = msecs ?? 0;
    if (callback) this.on("timeout", callback);
    return this;
  }

  override close(callback?: (err?: Error) => void): this {
    this.#http.preClose();
    super.close(callback);
    return this;
  }

  closeAllConnections(): void {
    this.#http.closeAllConnections();
  }

  _wsAttach(ws: WebSocketServer): void {
    this.#http.wsAttach(ws);
  }

  closeIdleConnections(): void {
    this.#http.closeIdleConnections();
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await new Promise<void>((resolve, reject) => this.close((err) => (err ? reject(err) : resolve())));
  }
}

export function createServer(requestListener?: RequestListener): Server;
export function createServer(options: ServerOptions, requestListener?: RequestListener): Server;
export function createServer(options?: ServerOptions | RequestListener, requestListener?: RequestListener): Server {
  if (typeof options === "function") return new Server(options);
  return new Server(options ?? {}, requestListener);
}

// The fields of a request's options `tls.connect` reads, which node hands it
// whole.
function connectOptionsOf(o: RequestOptions): tls.ConnectionOptions {
  const c: tls.ConnectionOptions = {
    port: o.port == null ? undefined : Number(o.port),
    host: o.host ?? undefined,
    localAddress: o.localAddress,
    localPort: o.localPort,
    family: o.family,
    lookup: o.lookup,
    timeout: o.timeout,
    noDelay: o.noDelay,
    keepAlive: o.keepAlive,
    keepAliveInitialDelay: o.keepAliveInitialDelay,
    servername: o.servername || undefined,
    ca: o.ca,
    cert: o.cert,
    key: o.key,
    ciphers: o.ciphers,
    rejectUnauthorized: o.rejectUnauthorized,
    checkServerIdentity: o.checkServerIdentity,
    ALPNProtocols: o.ALPNProtocols,
    minVersion: o.minVersion,
    maxVersion: o.maxVersion,
    secureContext: o.secureContext,
    session: o.session,
  };
  if (o.socketPath) c.path = o.socketPath;
  return c;
}

// What a PEM option adds to an agent's key, as node's `+=` writes it.
function pemKey(v: string | Buffer | Array<string | Buffer>): string {
  if (typeof v === "string") return v;
  if (Array.isArray(v)) return v.map((x) => (typeof x === "string" ? x : Buffer.from(x).toString())).join(",");
  return Buffer.from(v).toString();
}

export class Agent extends HttpAgent {
  maxCachedSessions: number;
  _sessionCache: { map: Map<string, Buffer>; list: string[] } = { map: new Map(), list: [] };
  #tls: AgentOptions;

  constructor(options?: AgentOptions) {
    const o: AgentOptions = { ...options };
    super({
      keepAlive: o.keepAlive,
      keepAliveMsecs: o.keepAliveMsecs,
      maxSockets: o.maxSockets,
      maxTotalSockets: o.maxTotalSockets,
      maxFreeSockets: o.maxFreeSockets,
      timeout: o.timeout,
      scheduling: o.scheduling,
      defaultPort: o.defaultPort ?? 443,
      protocol: o.protocol ?? "https:",
    });
    this.#tls = o;
    this.maxCachedSessions = o.maxCachedSessions ?? 100;
  }

  override createConnection(options: RequestOptions, _callback?: (err: Error | null, socket?: Socket) => void): Socket {
    const key = options._agentKey;
    const reuse = key !== undefined && key !== "" && options._perRequestIdentity === undefined;
    const c = connectOptionsOf(options);
    if (reuse && c.session === undefined) c.session = this._getSession(key);
    const socket = tls.connect(c);
    if (reuse) {
      socket.on("session", (session: Buffer) => this._cacheSession(key, session));
      socket.once("close", (hadError: boolean) => {
        if (hadError) this._evictSession(key);
      });
    }
    return socket;
  }

  _getSession(key: string): Buffer | undefined {
    return this._sessionCache.map.get(key);
  }

  _cacheSession(key: string, session: Buffer): void {
    if (this.maxCachedSessions === 0) return;
    const cache = this._sessionCache;
    if (cache.map.has(key)) {
      cache.map.set(key, session);
      return;
    }
    if (cache.list.length >= this.maxCachedSessions) {
      const old = cache.list.shift();
      if (old !== undefined) cache.map.delete(old);
    }
    cache.list.push(key);
    cache.map.set(key, session);
  }

  _evictSession(key: string): void {
    const cache = this._sessionCache;
    const at = cache.list.indexOf(key);
    if (at === -1) return;
    cache.list.splice(at, 1);
    cache.map.delete(key);
  }

  _checksIdentity(): boolean {
    return this.#tls.checkServerIdentity !== undefined;
  }

  override _another(): Agent {
    return new Agent();
  }

  override addRequest(req: ClientRequest, options: RequestOptions): void {
    super.addRequest(req, options);
  }

  override keepSocketAlive(socket: Socket): boolean {
    return super.keepSocketAlive(socket);
  }

  override _withOptions(options: RequestOptions): RequestOptions {
    const o = super._withOptions(options);
    const a = this.#tls;
    if (a.ca !== undefined) o.ca = a.ca;
    if (a.cert !== undefined) o.cert = a.cert;
    if (a.key !== undefined) o.key = a.key;
    if (a.ciphers !== undefined) o.ciphers = a.ciphers;
    if (a.rejectUnauthorized !== undefined) o.rejectUnauthorized = a.rejectUnauthorized;
    if (a.servername !== undefined) o.servername = a.servername;
    if (a.checkServerIdentity !== undefined) o.checkServerIdentity = a.checkServerIdentity;
    if (a.minVersion !== undefined) o.minVersion = a.minVersion;
    if (a.maxVersion !== undefined) o.maxVersion = a.maxVersion;
    if (a.secureContext !== undefined) o.secureContext = a.secureContext;
    return o;
  }

  override getName(options: RequestOptions = {}): string {
    let name = super.getName(options);
    name += ":";
    if (options.ca) name += pemKey(options.ca);
    name += ":";
    if (options.cert) name += pemKey(options.cert);
    name += "::";
    if (options.ciphers) name += options.ciphers;
    name += ":";
    if (options.key) name += pemKey(options.key);
    name += "::";
    if (options.rejectUnauthorized !== undefined) name += options.rejectUnauthorized ? "true" : "false";
    name += ":";
    if (options.servername && options.servername !== options.host) name += options.servername;
    name += ":";
    if (options.minVersion) name += options.minVersion;
    name += ":";
    if (options.maxVersion) name += options.maxVersion;
    name += "::::::::::";
    if (options._perRequestIdentity) name += `:${options._perRequestIdentity}`;
    return name;
  }
}

export const globalAgent: Agent = new Agent({ keepAlive: true, scheduling: "lifo", timeout: 5000 });

// node's `request`: the URL's fields under the options', and this module's
// agent as the default, which is what makes the protocol `https:`.
function makeRequest(
  input: string | URL | RequestOptions,
  options: RequestOptions | ((res: IncomingMessage) => void) | undefined,
  callback: ((res: IncomingMessage) => void) | undefined,
): ClientRequest {
  let opts: RequestOptions = {};
  let cb = callback;
  if (typeof input === "string") opts = urlToHttpOptions(new URL(input));
  else if (input instanceof URL) opts = urlToHttpOptions(input);
  else opts = { ...input };
  if (typeof options === "function") cb = options;
  else if (options) {
    const from = opts;
    opts = { ...options };
    opts.protocol ??= from.protocol;
    opts.hostname ??= from.hostname;
    opts.path ??= from.path;
    opts.port ??= from.port;
    opts.auth ??= from.auth;
  }
  if (opts.checkServerIdentity !== undefined && opts.checkServerIdentity !== tls.checkServerIdentity && !agentChecksIdentity(opts)) {
    opts._perRequestIdentity = ++perRequestIdentity;
  }
  opts._defaultAgent = globalAgent;
  return new ClientRequest(opts, cb);
}

let perRequestIdentity = 0;

// node's `hasAgentCheckServerIdentity`.
function agentChecksIdentity(options: RequestOptions): boolean {
  let agent = options.agent;
  if (agent === false) return false;
  if (agent === null || agent === undefined) {
    if (typeof options.createConnection === "function") return false;
    agent = globalAgent;
  }
  return agent instanceof Agent && agent._checksIdentity();
}

export function request(url: string | URL, options: RequestOptions, callback?: (res: IncomingMessage) => void): ClientRequest;
export function request(options: RequestOptions | string | URL, callback?: (res: IncomingMessage) => void): ClientRequest;
export function request(
  input: string | URL | RequestOptions,
  options?: RequestOptions | ((res: IncomingMessage) => void),
  callback?: (res: IncomingMessage) => void,
): ClientRequest {
  return makeRequest(input, options, callback);
}

export function get(url: string | URL, options: RequestOptions, callback?: (res: IncomingMessage) => void): ClientRequest;
export function get(options: RequestOptions | string | URL, callback?: (res: IncomingMessage) => void): ClientRequest;
export function get(
  input: string | URL | RequestOptions,
  options?: RequestOptions | ((res: IncomingMessage) => void),
  callback?: (res: IncomingMessage) => void,
): ClientRequest {
  const req = makeRequest(input, options, callback);
  req.end();
  return req;
}
