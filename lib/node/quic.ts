// `node:quic`, which is node's `internal/quic/quic.js` over the binding in
// `runtime/quic.c`: an endpoint is a UDP socket, a session is a QUIC
// connection on it, and a session whose ALPN is `h3` speaks HTTP/3, its
// streams carrying header blocks and bodies rather than bytes alone.
import { NodeError, invalidArgType, invalidArgValue } from "./internal/errors.ts";
import { connect as connectSession, endpoint as bindEndpoint } from "tsllvm:internal/quic";

type EndpointHandle = ReturnType<typeof bindEndpoint>;
type SessionHandle = ReturnType<typeof connectSession>;

const EV_HANDSHAKE = 1;
const EV_STREAM_OPEN = 2;
const EV_STREAM_CLOSE = 3;
const EV_STREAM_RESET = 4;
const EV_SESSION_CLOSE = 5;
const EV_WRITE_DONE = 6;
const EV_STOP_SENDING = 7;
const EV_ERROR = 8;

const HEADERS_INITIAL = 1;
const HEADERS_TRAILERS = 2;
const HEADERS_INFO = 3;

export const constants = {
  cc: { RENO: "reno", CUBIC: "cubic", BBR: "bbr" },
  DEFAULT_CIPHERS: "TLS_AES_128_GCM_SHA256:TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256",
  DEFAULT_GROUPS: "X25519:P-256:P-384:P-521",
};

export type Headers = Record<string, string | string[] | number | undefined>;
type Pem = string | Uint8Array;

export interface EndpointOptions {
  address?: { address?: string; port?: number } | string | undefined;
}

export interface SessionOptions {
  endpoint?: QuicEndpoint | EndpointOptions | undefined;
  alpn?: string | string[] | undefined;
  servername?: string | undefined;
  keys?: Pem | Pem[] | undefined;
  certs?: Pem | Pem[] | undefined;
  ca?: Pem | Pem[] | undefined;
  sni?: Record<string, { keys?: Pem | Pem[]; certs?: Pem | Pem[] }> | undefined;
  rejectUnauthorized?: boolean | undefined;
  verifyPeer?: string | undefined;
  onstream?: ((stream: QuicStream) => void) | undefined;
  onhandshake?: ((info: SessionInfo) => void) | undefined;
}

export interface SessionInfo {
  local: { address: string; port: number };
  remote: { address: string; port: number };
  servername: string;
  protocol: string;
}

export interface StreamOptions {
  headers?: Headers | undefined;
  body?: string | Uint8Array | undefined;
}

function pemText(v: Pem | Pem[] | undefined): string {
  if (v === undefined) return "";
  if (typeof v === "string") return v;
  if (Array.isArray(v)) {
    let out = "";
    for (const x of v) out += (typeof x === "string" ? x : Buffer.from(x).toString("latin1")) + "\n";
    return out;
  }
  return Buffer.from(v).toString("latin1");
}

function alpnText(alpn: string | string[] | undefined, server: boolean): string {
  const list = alpn === undefined ? ["h3"] : Array.isArray(alpn) ? alpn : [alpn];
  if (!server && list.length !== 1) throw invalidArgValue("options.alpn", alpn, "must be a single protocol for a client");
  for (let i = 0; i < list.length; i++) {
    const p = list[i]!;
    if (p.length === 0 || p.length > 255) throw invalidArgValue(`options.alpn[${i}]`, p, "must be between 1 and 255 characters");
  }
  return list.join(",");
}

function headerList(headers: Headers): string[] {
  const head: string[] = [];
  const rest: string[] = [];
  for (const raw of Object.keys(headers)) {
    const value = headers[raw];
    if (value === undefined) continue;
    const key = raw.toLowerCase();
    const into = key[0] === ":" ? head : rest;
    if (Array.isArray(value)) for (const v of value) into.push(key, String(v));
    else into.push(key, String(value));
  }
  return head.concat(rest);
}

function headerObject(list: string[]): Headers {
  const obj: Headers = {};
  for (let i = 0; i < list.length; i += 2) {
    const name = list[i]!;
    const value = list[i + 1]!;
    const had = obj[name];
    if (had === undefined) obj[name] = value;
    else if (Array.isArray(had)) had.push(value);
    else obj[name] = [String(had), value];
  }
  return obj;
}

function deferred<T>(): { promise: Promise<T>; resolve: (v: T) => void; reject: (e: Error) => void } {
  let resolve!: (v: T) => void;
  let reject!: (e: Error) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

export class QuicError extends Error {
  code: string;
  errorCode: number;
  constructor(message: string, code: number) {
    super(message);
    this.code = "ERR_QUIC_TRANSPORT_ERROR";
    this.errorCode = code;
  }
}

interface StreamWriter {
  writeSync(chunk: string | Uint8Array): boolean;
  write(chunk: string | Uint8Array): Promise<void>;
  endSync(): number;
  end(): Promise<void>;
  readonly desiredSize: number;
}

export class QuicStream {
  #session: QuicSession;
  #id: number;
  #chunks: Uint8Array[] = [];
  #ended = false;
  #waiting: ((done: boolean) => void) | null = null;
  #writes: Map<number, () => void> = new Map();
  #seq = 0;
  #writer: StreamWriter | null = null;
  #outEnded = false;
  #sentHeaders = false;
  #closed = deferred<void>();
  #destroyed = false;
  headers: Headers | undefined = undefined;
  onheaders: ((headers: Headers) => void) | undefined = undefined;
  ontrailers: ((trailers: Headers) => void) | undefined = undefined;
  oninfo: ((headers: Headers) => void) | undefined = undefined;
  onreset: ((code: number) => void) | undefined = undefined;
  onerror: ((err: Error) => void) | undefined = undefined;

  constructor(session: QuicSession, id: number) {
    this.#session = session;
    this.#id = id;
  }

  get id(): number {
    return this.#id;
  }
  get session(): QuicSession {
    return this.#session;
  }
  get direction(): "bidi" | "uni" {
    return (this.#id & 2) === 0 ? "bidi" : "uni";
  }
  get closed(): Promise<void> {
    return this.#closed.promise;
  }
  get destroyed(): boolean {
    return this.#destroyed;
  }

  _data(bytes: Uint8Array, fin: boolean): void {
    if (bytes.length > 0) this.#chunks.push(bytes);
    if (fin) this.#ended = true;
    const wake = this.#waiting;
    if (wake && (this.#chunks.length > 0 || this.#ended)) {
      this.#waiting = null;
      wake(false);
    }
  }

  _headers(kind: number, list: string[], fin: boolean): void {
    const obj = headerObject(list);
    if (kind === HEADERS_TRAILERS) {
      if (this.ontrailers) this.ontrailers(obj);
    } else {
      const status = obj[":status"];
      if (typeof status === "string" && status.startsWith("1")) {
        if (this.oninfo) this.oninfo(obj);
      } else {
        this.headers = obj;
        if (this.onheaders) this.onheaders(obj);
      }
    }
    if (fin) this._data(new Uint8Array(0), true);
  }

  _written(seq: number): void {
    const done = this.#writes.get(seq);
    if (done) {
      this.#writes.delete(seq);
      done();
    }
  }

  _closed(code: number): void {
    if (this.#destroyed) return;
    this.#destroyed = true;
    this._data(new Uint8Array(0), true);
    for (const done of this.#writes.values()) done();
    this.#writes.clear();
    if (code !== 0 && this.onreset) this.onreset(code);
    this.#closed.resolve(undefined);
  }

  // An HTTP/3 header block: the request or response, a 1xx, or the trailers
  // when `terminal` ends the stream with them.
  sendHeaders(headers: Headers, options?: { terminal?: boolean }): boolean {
    const h = this.#session._handle();
    if (!h) return false;
    const list = headerList(headers);
    const status = headers[":status"];
    let kind = HEADERS_INITIAL;
    if (this.#sentHeaders) kind = HEADERS_TRAILERS;
    else if (status !== undefined && String(status).startsWith("1") && String(status).length === 3) kind = HEADERS_INFO;
    const fin = !!options?.terminal;
    if (kind === HEADERS_INITIAL) this.#sentHeaders = true;
    if (fin) this.#outEnded = true;
    return h.sendHeaders(this.#id, list, kind, fin) === 0;
  }

  #queue(chunk: string | Uint8Array, done: () => void): void {
    const h = this.#session._handle();
    const bytes = typeof chunk === "string" ? Buffer.from(chunk) : Buffer.from(chunk);
    if (!h || this.#outEnded) {
      done();
      return;
    }
    const seq = ++this.#seq;
    this.#writes.set(seq, done);
    h.write(this.#id, bytes, seq);
  }

  get writer(): StreamWriter {
    if (this.#writer) return this.#writer;
    const writer: StreamWriter = {
      writeSync: (chunk) => {
        this.#queue(chunk, () => {});
        return true;
      },
      write: (chunk) => new Promise<void>((resolve) => this.#queue(chunk, resolve)),
      endSync: () => {
        this.#end();
        return 0;
      },
      end: () => {
        this.#end();
        return Promise.resolve();
      },
      desiredSize: 65536,
    };
    this.#writer = writer;
    return writer;
  }

  #end(): void {
    if (this.#outEnded) return;
    this.#outEnded = true;
    const h = this.#session._handle();
    if (h) h.end(this.#id);
  }

  setBody(body: string | Uint8Array | null): void {
    if (body !== null && body !== undefined) this.#queue(body, () => {});
    this.#end();
  }

  destroy(error?: Error, code = 0): void {
    if (this.#destroyed) return;
    const h = this.#session._handle();
    if (h) h.resetStream(this.#id, code);
    if (error && this.onerror) this.onerror(error);
    this._closed(code);
  }

  async *[Symbol.asyncIterator](): AsyncGenerator<Uint8Array> {
    for (;;) {
      const next = this.#chunks.shift();
      if (next) {
        yield next;
        continue;
      }
      if (this.#ended) return;
      await new Promise<boolean>((resolve) => {
        this.#waiting = resolve;
      });
    }
  }

  // The whole body as text, which is what a program reading a small one wants.
  async text(): Promise<string> {
    let out = "";
    const decoder = new TextDecoder();
    for await (const chunk of this) out += decoder.decode(chunk, { stream: true });
    return out + decoder.decode();
  }
}

export class QuicSession {
  #endpoint: QuicEndpoint;
  #handle: SessionHandle | null;
  #streams: Map<number, QuicStream> = new Map();
  #opened = deferred<SessionInfo>();
  #closed = deferred<void>();
  #isOpen = false;
  #destroyed = false;
  onstream: ((stream: QuicStream) => void) | undefined = undefined;
  onhandshake: ((info: SessionInfo) => void) | undefined = undefined;
  onerror: ((err: Error) => void) | undefined = undefined;

  constructor(endpoint: QuicEndpoint, handle: SessionHandle, options: SessionOptions) {
    this.#endpoint = endpoint;
    this.#handle = handle;
    this.onstream = options.onstream;
    this.onhandshake = options.onhandshake;
    this.#opened.promise.catch(() => {});
    handle.setCallbacks(
      (type, id, code, data) => this.#onEvent(type, id, code, data),
      (id, data, fin) => this.#stream(id)._data(data, fin),
      (id, kind, list, fin) => this.#stream(id)._headers(kind, list, fin),
    );
  }

  _handle(): SessionHandle | null {
    return this.#handle;
  }

  get endpoint(): QuicEndpoint {
    return this.#endpoint;
  }
  get opened(): Promise<SessionInfo> {
    return this.#opened.promise;
  }
  get closed(): Promise<void> {
    return this.#closed.promise;
  }
  get destroyed(): boolean {
    return this.#destroyed;
  }
  get path(): { local: { address: string; port: number }; remote: { address: string; port: number } } | undefined {
    const h = this.#handle;
    if (!h) return undefined;
    return { local: this.#endpoint.address, remote: { address: h.remoteAddress, port: h.remotePort } };
  }

  #stream(id: number): QuicStream {
    let stream = this.#streams.get(id);
    if (!stream) {
      stream = new QuicStream(this, id);
      this.#streams.set(id, stream);
      const created = stream;
      if (this.onstream) this.onstream(created);
    }
    return stream;
  }

  #onEvent(type: number, id: number, code: number, data: Buffer): void {
    switch (type) {
      case EV_HANDSHAKE: {
        const h = this.#handle;
        const info: SessionInfo = {
          local: this.#endpoint.address,
          remote: h ? { address: h.remoteAddress, port: h.remotePort } : { address: "", port: 0 },
          servername: h ? h.servername : "",
          protocol: data.toString("latin1"),
        };
        this.#isOpen = true;
        if (this.onhandshake) this.onhandshake(info);
        this.#opened.resolve(info);
        break;
      }
      case EV_STREAM_OPEN:
        this.#stream(id);
        break;
      case EV_STREAM_CLOSE:
      case EV_STREAM_RESET: {
        const stream = this.#streams.get(id);
        if (stream) {
          stream._closed(type === EV_STREAM_RESET ? code : 0);
          if (type === EV_STREAM_CLOSE) this.#streams.delete(id);
        }
        break;
      }
      case EV_STOP_SENDING:
        break;
      case EV_WRITE_DONE: {
        const stream = this.#streams.get(id);
        if (stream) stream._written(code);
        break;
      }
      case EV_ERROR: {
        const err = new QuicError(data.toString("latin1") || "the QUIC connection failed", code);
        if (!this.#isOpen) this.#opened.reject(err);
        if (this.onerror) this.onerror(err);
        break;
      }
      case EV_SESSION_CLOSE:
        this.#finish(code);
        break;
      default:
        break;
    }
  }

  #finish(code: number): void {
    if (this.#destroyed) return;
    this.#destroyed = true;
    for (const stream of this.#streams.values()) stream._closed(0);
    this.#streams.clear();
    if (!this.#isOpen) this.#opened.reject(new QuicError("the QUIC connection closed before its handshake", code));
    this.#handle = null;
    this.#endpoint._forget(this);
    this.#closed.resolve(undefined);
  }

  async createBidirectionalStream(options?: StreamOptions): Promise<QuicStream> {
    return this.#open(true, options);
  }

  async createUnidirectionalStream(options?: StreamOptions): Promise<QuicStream> {
    return this.#open(false, options);
  }

  async #open(bidi: boolean, options?: StreamOptions): Promise<QuicStream> {
    if (!this.#isOpen) await this.#opened.promise;
    const h = this.#handle;
    if (!h) throw new NodeError("ERR_INVALID_STATE", "Invalid state: Session is closed");
    const id = h.openStream(bidi);
    if (id < 0) throw new NodeError("ERR_QUIC_OPEN_STREAM_FAILED", "Failed to open stream");
    const stream = new QuicStream(this, id);
    this.#streams.set(id, stream);
    const headers = options?.headers;
    const body = options?.body;
    if (headers) stream.sendHeaders(headers, { terminal: body === undefined && !bidi });
    if (body !== undefined) stream.setBody(body);
    return stream;
  }

  close(): Promise<void> {
    const h = this.#handle;
    if (h) h.close(0);
    return this.#closed.promise;
  }

  destroy(error?: Error): void {
    const h = this.#handle;
    if (h) h.close(error ? 1 : 0);
    if (error && this.onerror) this.onerror(error);
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close();
  }
}

export class QuicEndpoint {
  #handle: EndpointHandle;
  #sessions: Set<QuicSession> = new Set();
  #closed = deferred<void>();
  #closing = false;
  #listening = false;

  constructor(options?: EndpointOptions) {
    let host = "127.0.0.1";
    let port = 0;
    const a = options?.address;
    if (typeof a === "string") {
      const at = a.lastIndexOf(":");
      if (at > 0) {
        host = a.slice(0, at).replace(/^\[|\]$/g, "");
        port = Number(a.slice(at + 1));
      } else {
        host = a;
      }
    } else if (a) {
      host = a.address ?? host;
      port = a.port ?? 0;
    }
    this.#handle = bindEndpoint(host, port);
  }

  get address(): { address: string; port: number } {
    return { address: this.#handle.address, port: this.#handle.port };
  }
  get listening(): boolean {
    return this.#listening;
  }
  get closed(): Promise<void> {
    return this.#closed.promise;
  }
  get sessions(): QuicSession[] {
    return [...this.#sessions];
  }

  _listen(onsession: (session: QuicSession) => void, options: SessionOptions): void {
    if (this.#listening) throw new NodeError("ERR_INVALID_STATE", "Invalid state: Endpoint is already listening");
    const named = options.sni ? Object.keys(options.sni).filter((name) => name !== "*") : [];
    if (named.length > 0) {
      throw new NodeError("ERR_FEATURE_UNAVAILABLE_ON_PLATFORM", `a QUIC endpoint here answers every name with the \`*\` identity, and \`sni\` names ${named.join(", ")}`);
    }
    const sni = options.sni?.["*"];
    const cert = pemText(sni?.certs ?? options.certs);
    const key = pemText(sni?.keys ?? options.keys);
    if (!cert || !key) throw invalidArgValue("options.sni", options.sni, "a listening endpoint needs a certificate and its key");
    this.#listening = true;
    this.#handle.listen(cert, key, alphaOrDefault(options.alpn), (handle) => {
      const session = new QuicSession(this, handle, options);
      this.#sessions.add(session);
      onsession(session);
    });
  }

  _connect(host: string, port: number, options: SessionOptions): QuicSession {
    const verify = options.rejectUnauthorized !== false && options.verifyPeer !== "never";
    const handle = connectSession(this.#handle, host, port, options.servername ?? "", alpnText(options.alpn, false), pemText(options.ca), verify);
    const session = new QuicSession(this, handle, options);
    this.#sessions.add(session);
    handle.start();
    return session;
  }

  _forget(session: QuicSession): void {
    this.#sessions.delete(session);
    if (this.#closing && this.#sessions.size === 0) this.#closed.resolve(undefined);
  }

  close(): Promise<void> {
    if (!this.#closing) {
      this.#closing = true;
      this.#listening = false;
      this.#handle.close();
      if (this.#sessions.size === 0) this.#closed.resolve(undefined);
    }
    return this.#closed.promise;
  }

  destroy(): void {
    for (const s of [...this.#sessions]) s.destroy();
    void this.close();
  }

  ref(): void {
    this.#handle.ref();
  }

  unref(): void {
    this.#handle.unref();
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close();
  }
}

function alphaOrDefault(alpn: string | string[] | undefined): string {
  return alpnText(alpn, true);
}

function endpointOf(given: QuicEndpoint | EndpointOptions | undefined): QuicEndpoint {
  if (given instanceof QuicEndpoint) return given;
  return new QuicEndpoint(given);
}

export async function listen(callback: (session: QuicSession) => void, options?: SessionOptions): Promise<QuicEndpoint> {
  if (typeof callback !== "function") throw invalidArgType("callback", "Function", callback);
  const o: SessionOptions = options ?? {};
  const endpoint = endpointOf(o.endpoint);
  endpoint._listen(callback, o);
  return endpoint;
}

export async function connect(address: string | { address: string; port: number }, options?: SessionOptions): Promise<QuicSession> {
  let host: string;
  let port: number;
  if (typeof address === "string") {
    const at = address.lastIndexOf(":");
    if (at <= 0) throw invalidArgValue("address", address, "must be host:port");
    host = address.slice(0, at).replace(/^\[|\]$/g, "");
    port = Number(address.slice(at + 1));
  } else {
    host = address.address;
    port = address.port;
  }
  const o: SessionOptions = options ?? {};
  const endpoint = endpointOf(o.endpoint);
  return endpoint._connect(host, port, o);
}
