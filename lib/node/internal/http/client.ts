// node's `_http_client.js`: `ClientRequest`, a request written to a socket
// an agent hands it and the response read back off the same socket.
import * as net from "../../net.ts";
import type { Socket, LookupFunction } from "../../net.ts";
import { addAbortSignal, finished } from "../../stream.ts";
import { NodeError, NodeTypeError, invalidArgType } from "../errors.ts";
import { HTTPParserResponse, ParseError, allocParser, checkIsHttpToken, freeParser, type HTTPParser } from "./common.ts";
import type { IncomingMessage } from "./incoming.ts";
import { OutgoingMessage, type OutgoingHttpHeader, type OutgoingHttpHeaders } from "./outgoing.ts";
import { Agent, connectOptions, globalAgent } from "./agent.ts";
import type { PeerCertificate, SecureContext, SecureVersion } from "../../tls.ts";
import { connReset } from "./server.ts";

export interface ClientRequestArgs {
  _defaultAgent?: Agent | undefined;
  agent?: Agent | boolean | undefined;
  auth?: string | null | undefined;
  createConnection?: ((options: ClientRequestArgs, oncreate: (err: Error | null, socket?: Socket) => void) => Socket | undefined) | undefined;
  defaultPort?: number | string | undefined;
  family?: number | undefined;
  headers?: OutgoingHttpHeaders | readonly string[] | undefined;
  hints?: number | undefined;
  host?: string | null | undefined;
  hostname?: string | null | undefined;
  insecureHTTPParser?: boolean | undefined;
  localAddress?: string | undefined;
  localPort?: number | undefined;
  lookup?: LookupFunction | undefined;
  maxHeaderSize?: number | undefined;
  method?: string | undefined;
  path?: string | null | undefined;
  port?: number | string | null | undefined;
  protocol?: string | null | undefined;
  setDefaultHeaders?: boolean | undefined;
  setHost?: boolean | undefined;
  signal?: AbortSignal | undefined;
  socketPath?: string | undefined;
  timeout?: number | undefined;
  uniqueHeaders?: Array<string | string[]> | undefined;
  joinDuplicateHeaders?: boolean | undefined;
  highWaterMark?: number | undefined;
  servername?: string | undefined;
  // `https.request`'s, which reach `tls.connect` through the agent.
  ca?: string | Buffer | Array<string | Buffer> | undefined;
  cert?: string | Buffer | Array<string | Buffer> | undefined;
  key?: string | Buffer | Array<string | Buffer> | undefined;
  ciphers?: string | undefined;
  rejectUnauthorized?: boolean | undefined;
  checkServerIdentity?: ((hostname: string, cert: PeerCertificate) => Error | undefined) | undefined;
  ALPNProtocols?: string[] | Uint8Array | undefined;
  minVersion?: SecureVersion | undefined;
  maxVersion?: SecureVersion | undefined;
  secureContext?: SecureContext | undefined;
  session?: Buffer | undefined;
  // What an agent adds to the options it connects with.
  _agentKey?: string | undefined;
  // `https.request`'s own `checkServerIdentity`, numbered so the request's
  // socket is pooled apart and resumes no session: a resumption skips the
  // check the program asked for.
  _perRequestIdentity?: number | undefined;
  encoding?: null | undefined;
  noDelay?: boolean | undefined;
  keepAlive?: boolean | undefined;
  keepAliveInitialDelay?: number | undefined;
}

export interface RequestOptions extends ClientRequestArgs {}

export interface InformationEvent {
  statusCode: number;
  statusMessage: string;
  httpVersion: string;
  httpVersionMajor: number;
  httpVersionMinor: number;
  headers: NodeJS.Dict<string | string[]>;
  rawHeaders: string[];
}

const INVALID_PATH_REGEX = /[^!-ÿ]/;

function validateHost(host: string | null | undefined, name: string): string | null | undefined {
  if (host !== null && host !== undefined && typeof host !== "string") {
    throw invalidArgType(`options.${name}`, ["string", "undefined", "null"], host);
  }
  return host;
}

// `{ ...base, ...options }` for the fields a URL can have set.
function overlay(base: RequestOptions, options: RequestOptions): RequestOptions {
  const o: RequestOptions = { ...options };
  o.protocol ??= base.protocol;
  o.hostname ??= base.hostname;
  o.path ??= base.path;
  o.port ??= base.port;
  o.auth ??= base.auth;
  return o;
}

export function urlToHttpOptions(url: URL): RequestOptions {
  const options: RequestOptions = {
    protocol: url.protocol,
    hostname: url.hostname.startsWith("[") ? url.hostname.slice(1, -1) : url.hostname,
    path: `${url.pathname || ""}${url.search || ""}`,
  };
  if (url.port !== "") options.port = Number(url.port);
  if (url.username || url.password) {
    options.auth = `${decodeURIComponent(url.username)}:${decodeURIComponent(url.password)}`;
  }
  return options;
}

function statusIsInformational(status: number | undefined): boolean {
  return status !== undefined && status < 200 && status >= 100 && status !== 101;
}

export class ClientRequest extends OutgoingMessage {
  agent: Agent | undefined;
  method: string;
  host: string;
  protocol: string;
  res: IncomingMessage | null = null;
  aborted = false;
  timeoutCb: (() => void) | null = null;
  upgradeOrConnect = false;
  parser: HTTPParser | null = null;
  maxHeadersCount: number | null = null;
  reusedSocket = false;
  socketPath: string | undefined;
  timeout: number | undefined;
  maxHeaderSize: number | undefined;
  insecureHTTPParser: boolean | undefined;
  joinDuplicateHeaders: boolean | undefined;
  createConnectionFn: ClientRequestArgs["createConnection"];
  _ended = false;
  #path: string;
  #closed = false;
  #error: Error | null = null;
  // node's `this.#onSocketData` and the rest, which read the request off the
  // socket's `_httpMessage`; here each is this request's own.
  #onSocketData = (d: Buffer): void => {
    const s = this.socket;
    if (s) this._socketData(s, d);
  };
  #onSocketEnd = (): void => {
    const s = this.socket;
    if (!s) return;
    this._socketEnded(s);
    const parser = s.parser;
    if (parser) {
      parser.finish();
      freeParser(parser, this, s);
    }
    s.destroy();
  };
  #onSocketClose = (): void => {
    const s = this.socket;
    if (s) this._socketClosed(s);
  };
  // Registered before the request has the socket as its own, so the socket
  // is the one it was handed.
  #errorSocket: Socket | null = null;
  #onSocketError = (err: Error): void => {
    const s = this.#errorSocket;
    if (!s) return;
    this._socketErrored(s, err);
    const parser = s.parser;
    if (parser) {
      parser.finish();
      freeParser(parser, this, s);
    }
    s.removeListener("data", this.#onSocketData);
    s.removeListener("end", this.#onSocketEnd);
    s.destroy();
  };
  #onSocketDrain = (): void => {
    if (!this.finished && this.writableNeedDrain) this.emit("drain");
  };
  #onResponseTimeout = (): void => {
    this.res?.emit("timeout");
  };

  constructor(input: string | URL | RequestOptions, options?: RequestOptions | ((res: IncomingMessage) => void), cb?: (res: IncomingMessage) => void) {
    // node's `(input, options, cb)`: a URL or its string, then options laid
    // over what it says; or options alone, then the callback.
    let opts: RequestOptions;
    if (typeof input === "string" || input instanceof URL) {
      const base = urlToHttpOptions(typeof input === "string" ? new URL(input) : input);
      if (typeof options === "function") {
        cb = options;
        opts = base;
      } else {
        opts = options ? overlay(base, options) : base;
      }
    } else {
      if (typeof options === "function") cb = options;
      opts = { ...input };
    }
    super({ highWaterMark: opts.highWaterMark });
    let agent: Agent | undefined;
    const defaultAgent = opts._defaultAgent ?? globalAgent;
    const given = opts.agent;
    if (given === false) agent = defaultAgent._another();
    else if (given === null || given === undefined || given === true) {
      if (typeof opts.createConnection !== "function") agent = defaultAgent;
    } else if (given instanceof Agent) agent = given;
    else throw invalidArgType("options.agent", ["Agent-like Object", "undefined", "false"], given);
    this.agent = agent;
    const protocol = opts.protocol || defaultAgent.protocol;
    const expected = agent?.protocol ?? defaultAgent.protocol;
    if (opts.path) {
      if (INVALID_PATH_REGEX.test(String(opts.path))) {
        throw new NodeTypeError("ERR_UNESCAPED_CHARACTERS", "Request path contains unescaped characters");
      }
    }
    if (protocol !== expected) {
      throw new NodeTypeError("ERR_INVALID_PROTOCOL", `Protocol "${protocol}" not supported. Expected "${expected}"`);
    }
    const defaultPort = opts.defaultPort || agent?.defaultPort;
    const port = opts.port || defaultPort || 80;
    const host = validateHost(opts.hostname, "hostname") || validateHost(opts.host, "host") || "localhost";
    const connectOpts: RequestOptions = { ...opts, port, host };
    delete connectOpts.signal;
    const setHost = opts.setHost !== undefined ? Boolean(opts.setHost) : opts.setDefaultHeaders !== false;
    this._removedConnection = opts.setDefaultHeaders === false;
    this._removedContLen = opts.setDefaultHeaders === false;
    this._removedTE = opts.setDefaultHeaders === false;
    this.socketPath = opts.socketPath;
    if (opts.timeout !== undefined) this.timeout = opts.timeout;
    if (opts.signal) addAbortSignal(opts.signal, this);
    let method = opts.method;
    if (method != null && typeof method !== "string") throw invalidArgType("options.method", "string", method);
    if (method) {
      if (!checkIsHttpToken(method)) throw new NodeTypeError("ERR_INVALID_HTTP_TOKEN", `Method must be a valid HTTP token ["${method}"]`);
      method = method.toUpperCase();
    } else {
      method = "GET";
    }
    this.method = method;
    this.maxHeaderSize = opts.maxHeaderSize;
    this.insecureHTTPParser = opts.insecureHTTPParser;
    this.joinDuplicateHeaders = opts.joinDuplicateHeaders;
    this.createConnectionFn = opts.createConnection;
    this.#path = opts.path || "/";
    if (cb) this.once("response", cb);
    this.useChunkedEncodingByDefault = !(method === "GET" || method === "HEAD" || method === "DELETE" || method === "OPTIONS" || method === "TRACE" || method === "CONNECT");
    this.host = host;
    this.protocol = protocol;
    if (this.agent) {
      if (!this.agent.keepAlive && !Number.isFinite(this.agent.maxSockets)) {
        this._last = true;
        this.shouldKeepAlive = false;
      } else {
        this._last = false;
        this.shouldKeepAlive = true;
      }
    }
    let hostHeader = host;
    const colon = hostHeader.indexOf(":");
    if (colon !== -1 && hostHeader.includes(":", colon + 1) && hostHeader.charCodeAt(0) !== 91) hostHeader = `[${hostHeader}]`;
    if (port && Number(port) !== Number(defaultPort)) hostHeader += ":" + port;
    const headers = opts.headers;
    if (!Array.isArray(headers)) {
      const record = headers as OutgoingHttpHeaders | undefined;
      if (record) {
        for (const key of Object.keys(record)) this.setHeader(key, record[key] as OutgoingHttpHeader);
      }
      if (host && !this.getHeader("host") && setHost) {
        this.setHeader("Host", method === "CONNECT" && opts.path ? String(this.#path) : hostHeader);
      }
      if (opts.auth && !this.getHeader("Authorization")) {
        this.setHeader("Authorization", "Basic " + Buffer.from(opts.auth).toString("base64"));
      }
      if (this.getHeader("expect")) {
        if (this._header) throw new NodeError("ERR_HTTP_HEADERS_SENT", "Cannot render headers after they are sent to the client");
        this._storeHeader(this.method + " " + this.path + " HTTP/1.1\r\n", null);
      }
    } else {
      this._storeHeader(this.method + " " + this.path + " HTTP/1.1\r\n", headers as readonly string[]);
    }
    this._setUniqueHeaders(flattenUnique(opts.uniqueHeaders));
    if (this.agent) {
      this.agent.addRequest(this, connectOpts);
    } else {
      this._last = true;
      this.shouldKeepAlive = false;
      const c: RequestOptions = { ...connectOpts };
      if (c.socketPath) c.path = c.socketPath;
      else c.path = undefined;
      const create = c.createConnection;
      if (typeof create === "function") {
        let done = false;
        const oncreate = (err: Error | null, socket?: Socket): void => {
          if (done) return;
          done = true;
          if (err || !socket) process.nextTick(() => this.#emitError(err ?? new Error("createConnection failed")));
          else this.onSocket(socket);
        };
        try {
          const s = create(c, oncreate);
          if (s) oncreate(null, s);
        } catch (e) {
          oncreate(e as Error);
        }
      } else {
        this.onSocket(net.createConnection(connectOptions(c)));
      }
    }
  }

  get path(): string {
    return this.#path;
  }
  set path(value: string) {
    this.#path = value;
  }

  override hasAgent(): boolean {
    return !!this.agent;
  }

  override get closed(): boolean {
    return this.#closed;
  }

  #emitClose(): void {
    this.#closed = true;
    this.emit("close");
  }

  #emitError(err: Error): void {
    this.emit("error", err);
  }

  override _implicitHeader(): void {
    if (this._header) throw new NodeError("ERR_HTTP_HEADERS_SENT", "Cannot render headers after they are sent to the client");
    this._storeHeader(this.method + " " + this.path + " HTTP/1.1\r\n", null);
  }

  abort(): void {
    if (this.aborted) return;
    this.aborted = true;
    process.nextTick(() => this.emit("abort"));
    this.destroy();
  }

  override destroy(err?: Error | null): this {
    if (this.destroyed) return this;
    this.destroyed = true;
    if (this.res) this.res._dump();
    if (this.writableFinished && this.res?.complete) return this;
    this.#error = err ?? null;
    const socket = this.socket;
    if (socket) socket.destroy(err ?? undefined);
    return this;
  }

  onSocket(socket: Socket | null, err?: Error): void {
    if (socket && !err) {
      socket._httpMessage = this;
      this.#errorSocket = socket;
      socket.on("error", this.#onSocketError);
    }
    process.nextTick(() => this.#onSocketNT(socket, err));
  }

  #onSocketNT(socket: Socket | null, err: Error | undefined): void {
    if (this.destroyed || err) {
      this.destroyed = true;
      const finish = (e: Error | null | undefined): void => {
        let reason = e;
        if (!this.aborted && !reason) reason = connReset("socket hang up");
        if (reason && !socket?._hadError) this.#emitError(reason);
        this.#emitClose();
      };
      if (socket) {
        if (!err && this.agent && !socket.destroyed) {
          socket.emit("free");
          socket.removeListener("error", this.#onSocketError);
        } else {
          finished(socket.destroy(err ?? this.#error ?? undefined), (er?: Error | null) => {
            let e: Error | null | undefined = er;
            if (e && (e as NodeJS.ErrnoException).code === "ERR_STREAM_PREMATURE_CLOSE") e = null;
            finish(e || err);
          });
          return;
        }
      }
      finish(err ?? this.#error);
      return;
    }
    this.#tickOnSocket(socket!);
    this._flush();
  }

  #tickOnSocket(socket: Socket): void {
    const parser = allocParser(HTTPParserResponse, this.maxHeaderSize || 16384, !!this.insecureHTTPParser);
    this.socket = socket;
    parser.socket = socket;
    parser.outgoing = this;
    this.parser = parser;
    socket.parser = parser;
    socket._httpMessage = this;
    if (typeof this.maxHeadersCount === "number") parser.maxHeaderPairs = this.maxHeadersCount;
    parser.joinDuplicateHeaders = !!this.joinDuplicateHeaders;
    parser.onIncoming = (res, keepAlive) => this.#parserOnIncoming(socket, res, keepAlive);
    socket.on("data", this.#onSocketData);
    socket.on("end", this.#onSocketEnd);
    socket.on("close", this.#onSocketClose);
    socket.on("drain", this.#onSocketDrain);
    if (this.timeout !== undefined || this.agent?.options.timeout) this.#listenSocketTimeout();
    this.emit("socket", socket);
  }

  #listenSocketTimeout(): void {
    if (this.timeoutCb) return;
    const cb = (): void => {
      this.emit("timeout");
    };
    this.timeoutCb = cb;
    if (this.socket) this.socket.once("timeout", cb);
    else this.on("socket", (socket: Socket) => socket.once("timeout", cb));
  }

  #parserOnIncoming(socket: Socket, res: IncomingMessage, shouldKeepAlive: boolean): number {
    if (this.res) {
      socket.destroy();
      if (socket.parser) {
        socket.parser.incoming = this.res;
        this.res._skipPendingData = true;
      }
      return 0;
    }
    this.res = res;
    if (res.upgrade) return 2;
    if (this.method === "CONNECT") {
      res.upgrade = true;
      return 2;
    }
    if (statusIsInformational(res.statusCode)) {
      this.res = null;
      if (res.statusCode === 100) this.emit("continue");
      const info: InformationEvent = {
        statusCode: res.statusCode!,
        statusMessage: res.statusMessage!,
        httpVersion: res.httpVersion,
        httpVersionMajor: res.httpVersionMajor,
        httpVersionMinor: res.httpVersionMinor,
        headers: res.headers,
        rawHeaders: res.rawHeaders,
      };
      this.emit("information", info);
      return 1;
    }
    if (this.shouldKeepAlive && !shouldKeepAlive && !this.upgradeOrConnect) this.shouldKeepAlive = false;
    res.req = this;
    res.on("end", () => this.#responseOnEnd(res));
    this.on("finish", () => {
      if (this.shouldKeepAlive && this._ended && !this.destroyed) this.#responseKeepAlive();
    });
    socket.on("timeout", this.#onResponseTimeout);
    if (this.aborted || !this.emit("response", res)) res._dump();
    if (this.method === "HEAD") return 1;
    if (res.statusCode === 304) {
      res.complete = true;
      return 1;
    }
    return 0;
  }

  #responseOnEnd(_res: IncomingMessage): void {
    const socket = this.socket;
    if (socket) {
      if (this.timeoutCb) socket.removeListener("timeout", this.timeoutCb);
      socket.removeListener("timeout", this.#onResponseTimeout);
    }
    this._ended = true;
    if (!this.shouldKeepAlive) {
      if (socket?.writable) socket.destroySoon();
    } else if (this.writableFinished && !_res.aborted) {
      this.#responseKeepAlive();
    }
  }

  #responseKeepAlive(): void {
    const socket = this.socket!;
    if (this.timeoutCb) {
      socket.setTimeout(0, this.timeoutCb);
      this.timeoutCb = null;
    }
    socket.removeListener("close", this.#onSocketClose);
    socket.removeListener("error", this.#onSocketError);
    socket.removeListener("data", this.#onSocketData);
    socket.removeListener("end", this.#onSocketEnd);
    process.nextTick(() => {
      this.#emitClose();
      if (this.socket) this.socket.emit("free");
    });
    this.destroyed = true;
    if (this.res) this.res.socket = null;
  }

  // What `this.#onSocketClose` does for the request on this socket.
  _socketClosed(socket: Socket): void {
    const parser = socket.parser;
    const res = this.res;
    this.destroyed = true;
    if (res) {
      if (!res.complete) res.destroy(connReset("aborted"));
      this.#emitClose();
      if (!res.aborted && res.readable) res.push(null);
    } else {
      if (!socket._hadError) {
        socket._hadError = true;
        this.#emitError(connReset("socket hang up"));
      }
      this.#emitClose();
    }
    this.outputData.length = 0;
    if (parser) {
      parser.finish();
      freeParser(parser, this, socket);
    }
  }

  _socketErrored(socket: Socket, err: Error): void {
    socket._hadError = true;
    this.#emitError(err);
  }

  _socketEnded(socket: Socket): void {
    if (!this.res && !socket._hadError) {
      socket._hadError = true;
      this.#emitError(connReset("socket hang up"));
    }
  }

  _socketData(socket: Socket, d: Buffer): void {
    const parser = socket.parser;
    if (!parser) return;
    const ret = parser.execute(d);
    if (ret instanceof ParseError) {
      ret.rawPacket = d;
      freeParser(parser, this, socket);
      socket.removeListener("data", this.#onSocketData);
      socket.removeListener("end", this.#onSocketEnd);
      socket.destroy();
      socket._hadError = true;
      this.#emitError(ret);
    } else if (parser.incoming?.upgrade) {
      const res = parser.incoming;
      this.res = res;
      socket.removeListener("data", this.#onSocketData);
      socket.removeListener("end", this.#onSocketEnd);
      socket.removeListener("drain", this.#onSocketDrain);
      if (this.timeoutCb) socket.removeListener("timeout", this.timeoutCb);
      socket.removeListener("timeout", this.#onResponseTimeout);
      parser.finish();
      freeParser(parser, this, socket);
      const bodyHead = d.subarray(ret, d.length);
      const eventName = this.method === "CONNECT" ? "connect" : "upgrade";
      if (this.listenerCount(eventName) > 0) {
        this.upgradeOrConnect = true;
        socket.emit("agentRemove");
        socket.removeListener("close", this.#onSocketClose);
        socket.removeListener("error", this.#onSocketError);
        socket._httpMessage = null;
        socket.readableFlowing = null;
        this.emit(eventName, res, socket, bodyHead);
        this.destroyed = true;
        this.#emitClose();
      } else {
        socket.destroy();
      }
    } else if (parser.incoming?.complete && !statusIsInformational(parser.incoming.statusCode)) {
      socket.removeListener("data", this.#onSocketData);
      socket.removeListener("end", this.#onSocketEnd);
      socket.removeListener("drain", this.#onSocketDrain);
      freeParser(parser, this, socket);
    }
  }

  override setTimeout(msecs: number, callback?: () => void): this {
    if (this._ended) return this;
    this.#listenSocketTimeout();
    if (callback) this.once("timeout", callback);
    if (this.socket) setSocketTimeout(this.socket, msecs);
    else this.once("socket", (sock: Socket) => setSocketTimeout(sock, msecs));
    return this;
  }

  setNoDelay(noDelay?: boolean): void {
    this.#deferToConnect((s) => s.setNoDelay(noDelay));
  }

  setSocketKeepAlive(enable?: boolean, initialDelay?: number): void {
    this.#deferToConnect((s) => s.setKeepAlive(enable, initialDelay));
  }

  clearTimeout(cb?: () => void): void {
    this.setTimeout(0, cb);
  }

  #deferToConnect(call: (s: Socket) => void): void {
    const onSocket = (): void => {
      const s = this.socket!;
      if (s.writable) call(s);
      else s.once("connect", () => call(s));
    };
    if (!this.socket) this.once("socket", onSocket);
    else onSocket();
  }
}

function setSocketTimeout(sock: Socket, msecs: number): void {
  if (sock.connecting) sock.once("connect", () => sock.setTimeout(msecs));
  else sock.setTimeout(msecs);
}

function flattenUnique(headers: Array<string | string[]> | undefined): string[] | null {
  if (!headers) return null;
  const out: string[] = [];
  for (const h of headers) {
    if (Array.isArray(h)) out.push(...h);
    else out.push(h);
  }
  return out;
}

export function request(url: string | URL, options: RequestOptions, callback?: (res: IncomingMessage) => void): ClientRequest;
export function request(options: RequestOptions | string | URL, callback?: (res: IncomingMessage) => void): ClientRequest;
export function request(
  url: string | URL | RequestOptions,
  options?: RequestOptions | ((res: IncomingMessage) => void),
  callback?: (res: IncomingMessage) => void,
): ClientRequest {
  return new ClientRequest(url, options, callback);
}

export function get(url: string | URL, options: RequestOptions, callback?: (res: IncomingMessage) => void): ClientRequest;
export function get(options: RequestOptions | string | URL, callback?: (res: IncomingMessage) => void): ClientRequest;
export function get(
  url: string | URL | RequestOptions,
  options?: RequestOptions | ((res: IncomingMessage) => void),
  callback?: (res: IncomingMessage) => void,
): ClientRequest {
  const req = new ClientRequest(url, options, callback);
  req.end();
  return req;
}
