// node's `internal/http2/core.js` over `ferrits:internal/http2_session`: the
// session reads every chunk its socket gives through nghttp2 and writes back
// what nghttp2 answers, and a stream is a `Duplex` whose body nghttp2 pulls as
// the flow-control windows allow.
import * as fs from "../../fs.ts";
import * as net from "../../net.ts";
import type { Socket } from "../../net.ts";
import * as tls from "../../tls.ts";
import { EventEmitter } from "../../events.ts";
import { Duplex } from "../../stream.ts";
import { NodeError, NodeRangeError, NodeTypeError, invalidArgType, invalidArgValue } from "../errors.ts";
import { checkIsHttpToken } from "../http/common.ts";
import { create as createHandle, strerror } from "ferrits:internal/http2_session";
import { constants } from "./constants.ts";
import { compatRequest } from "./compat.ts";
import type { Http2ServerRequest, Http2ServerResponse } from "./compat.ts";

type Handle = ReturnType<typeof createHandle>;

const EV_STREAM_END = 1;
const EV_STREAM_CLOSE = 2;
const EV_SETTINGS = 3;
const EV_SETTINGS_ACK = 4;
const EV_PING_ACK = 6;
const EV_GOAWAY = 7;
const EV_RST_STREAM = 8;
const EV_FRAME_ERROR = 9;
const EV_WRITE_DONE = 10;
const EV_WANT_TRAILERS = 11;
const EV_ALTSVC = 13;
const EV_ORIGIN = 14;

// The most an ALTSVC or ORIGIN frame carries, which is node's `kMaxALTSVC`.
const MAX_ALTSVC = 2 ** 14 - 2;
const QUOTED_STRING = /^[\x09\x20-\x5b\x5d-\x7e\x80-\xff]*$/;

function urlOrigin(url: string): string {
  try {
    return new URL(url).origin;
  } catch {
    return "null";
  }
}

// node's `utcDate`, made once a second.
let dateCache = "";
let dateSecond = -1;
function utcDate(): string {
  const now = Date.now();
  const second = Math.floor(now / 1000);
  if (second !== dateSecond) {
    dateSecond = second;
    dateCache = new Date(now).toUTCString();
  }
  return dateCache;
}

const HCAT_RESPONSE = 1;
const HCAT_PUSH_RESPONSE = 2;

const FLAG_END_STREAM = 0x1;

const NO_ERROR = 0;
const INTERNAL_ERROR = 2;
const CANCEL = 8;
const REFUSED_STREAM = 7;

// A header block, the pseudo-headers among the rest: `:status` is a number
// and every other value a string or, for a field written more than once, the
// list of them.
export type IncomingHttpHeaders = NodeJS.Dict<string | string[] | number>;
export type OutgoingHttpHeaders = NodeJS.Dict<string | string[] | number>;

export interface Settings {
  headerTableSize?: number | undefined;
  enablePush?: boolean | undefined;
  initialWindowSize?: number | undefined;
  maxFrameSize?: number | undefined;
  maxConcurrentStreams?: number | undefined;
  maxHeaderListSize?: number | undefined;
  maxHeaderSize?: number | undefined;
  enableConnectProtocol?: boolean | undefined;
}

export interface SessionState {
  effectiveLocalWindowSize: number;
  effectiveRecvDataLength: number;
  nextStreamID: number;
  localWindowSize: number;
  lastProcStreamID: number;
  remoteWindowSize: number;
  outboundQueueSize: number;
  deflateDynamicTableSize: number;
  inflateDynamicTableSize: number;
}

export interface StreamState {
  localWindowSize: number;
  state: number;
  localClose: number;
  remoteClose: number;
  sumDependencyWeight: number;
  weight: number;
}

export interface SessionOptions {
  maxDeflateDynamicTableSize?: number | undefined;
  maxSessionMemory?: number | undefined;
  maxHeaderListPairs?: number | undefined;
  maxOutstandingPings?: number | undefined;
  maxSendHeaderBlockLength?: number | undefined;
  paddingStrategy?: number | undefined;
  peerMaxConcurrentStreams?: number | undefined;
  settings?: Settings | undefined;
  unknownProtocolTimeout?: number | undefined;
}

export interface ClientSessionOptions extends SessionOptions {
  maxReservedRemoteStreams?: number | undefined;
  maxOriginSetSize?: number | undefined;
  protocol?: "http:" | "https:" | undefined;
  createConnection?: ((authority: URL, option: SessionOptions) => Socket) | undefined;
}

export interface SecureClientSessionOptions extends ClientSessionOptions {
  ca?: string | Buffer | Array<string | Buffer> | undefined;
  cert?: string | Buffer | Array<string | Buffer> | undefined;
  key?: string | Buffer | Array<string | Buffer> | undefined;
  rejectUnauthorized?: boolean | undefined;
  servername?: string | undefined;
  checkServerIdentity?: ((hostname: string, cert: tls.PeerCertificate) => Error | undefined) | undefined;
  host?: string | undefined;
  port?: number | undefined;
}

export interface ServerOptions extends SessionOptions {
  allowHTTP1?: boolean | undefined;
}

export interface SecureServerOptions extends ServerOptions, tls.TlsOptions {}

export interface ClientSessionRequestOptions {
  endStream?: boolean | undefined;
  exclusive?: boolean | undefined;
  parent?: number | undefined;
  weight?: number | undefined;
  waitForTrailers?: boolean | undefined;
  signal?: AbortSignal | undefined;
}

export interface ServerStreamResponseOptions {
  endStream?: boolean | undefined;
  waitForTrailers?: boolean | undefined;
  sendDate?: boolean | undefined;
}

export interface ServerStreamFileResponseOptions {
  statCheck?: ((stats: fs.Stats, headers: OutgoingHttpHeaders, statOptions: { offset: number; length: number }) => void | boolean) | undefined;
  waitForTrailers?: boolean | undefined;
  offset?: number | undefined;
  length?: number | undefined;
  sendDate?: boolean | undefined;
}

export interface ServerStreamFileResponseOptionsWithError extends ServerStreamFileResponseOptions {
  onError?: ((err: NodeJS.ErrnoException) => void) | undefined;
}

// The settings and their ids, in the order node packs and reports them.
const SETTINGS: Array<[string, number]> = [
  ["headerTableSize", 1],
  ["enablePush", 2],
  ["initialWindowSize", 4],
  ["maxFrameSize", 5],
  ["maxConcurrentStreams", 3],
  ["maxHeaderListSize", 6],
  ["enableConnectProtocol", 8],
];

const MAX_U32 = 4294967295;
const MAX_WINDOW = 2147483647;

export function getDefaultSettings(): Settings {
  return {
    headerTableSize: 4096,
    enablePush: true,
    initialWindowSize: 4194304,
    maxFrameSize: 16384,
    maxConcurrentStreams: MAX_U32,
    maxHeaderSize: 65535,
    maxHeaderListSize: 65535,
    enableConnectProtocol: false,
  };
}

function settingRange(name: string, value: number, min: number, max: number): void {
  if (typeof value !== "number" || value < min || value > max) {
    throw new NodeRangeError("ERR_HTTP2_INVALID_SETTING_VALUE", `Invalid value for setting "${name}": ${value}`);
  }
}

// node's `validateSettings`, as the ids and values the binding takes.
function settingPairs(settings: Settings): number[] {
  const out: number[] = [];
  const num = (name: string, id: number, value: number | undefined, min: number, max: number): void => {
    if (value === undefined) return;
    settingRange(name, value, min, max);
    out.push(id, Math.trunc(value));
  };
  const flag = (name: string, id: number, value: boolean | undefined): void => {
    if (value === undefined) return;
    if (typeof value !== "boolean") {
      throw new NodeTypeError("ERR_HTTP2_INVALID_SETTING_VALUE", `Invalid value for setting "${name}": ${String(value)}`);
    }
    out.push(id, value ? 1 : 0);
  };
  num("headerTableSize", 1, settings.headerTableSize, 0, MAX_U32);
  flag("enablePush", 2, settings.enablePush);
  num("initialWindowSize", 4, settings.initialWindowSize, 0, MAX_WINDOW);
  num("maxFrameSize", 5, settings.maxFrameSize, 16384, 16777215);
  num("maxConcurrentStreams", 3, settings.maxConcurrentStreams, 0, MAX_U32);
  num("maxHeaderListSize", 6, settings.maxHeaderListSize ?? settings.maxHeaderSize, 0, MAX_U32);
  flag("enableConnectProtocol", 8, settings.enableConnectProtocol);
  return out;
}

export function getPackedSettings(settings?: Settings): Buffer {
  const pairs = settingPairs(settings ?? {});
  const ordered: number[] = [];
  for (const [, id] of SETTINGS) {
    for (let i = 0; i < pairs.length; i += 2) if (pairs[i] === id) ordered.push(id, pairs[i + 1]!);
  }
  const buf = Buffer.alloc(ordered.length * 3);
  for (let i = 0, at = 0; i < ordered.length; i += 2, at += 6) {
    buf.writeUInt16BE(ordered[i]!, at);
    buf.writeUInt32BE(ordered[i + 1]!, at + 2);
  }
  return buf;
}

export function getUnpackedSettings(buf: Uint8Array, options?: { validate?: boolean }): Settings {
  if (buf.length % 6 !== 0) throw new NodeRangeError("ERR_HTTP2_INVALID_PACKED_SETTINGS_LENGTH", "Packed settings length must be a multiple of six");
  const b = Buffer.from(buf);
  const out: Settings = {};
  for (let at = 0; at < b.length; at += 6) {
    const id = b.readUInt16BE(at);
    const value = b.readUInt32BE(at + 2);
    if (id === 1) out.headerTableSize = value;
    else if (id === 2) out.enablePush = value !== 0;
    else if (id === 3) out.maxConcurrentStreams = value;
    else if (id === 4) out.initialWindowSize = value;
    else if (id === 5) out.maxFrameSize = value;
    else if (id === 6) out.maxHeaderListSize = out.maxHeaderSize = value;
    else if (id === 8) out.enableConnectProtocol = value !== 0;
  }
  if (options?.validate) settingPairs(out);
  return out;
}

export const sensitiveHeaders: unique symbol = Symbol("nodejs.http2.sensitiveHeaders");

const SINGLE_VALUE = new Set([
  ":status", ":method", ":authority", ":scheme", ":path", ":protocol", "access-control-allow-credentials",
  "access-control-max-age", "access-control-request-method", "age", "authorization", "content-encoding",
  "content-language", "content-length", "content-location", "content-md5", "content-range", "content-type",
  "date", "dnt", "etag", "expires", "from", "host", "if-match", "if-modified-since", "if-none-match", "if-range",
  "if-unmodified-since", "last-modified", "location", "max-forwards", "proxy-authorization", "range",
  "referer", "retry-after", "tk", "upgrade-insecure-requests", "user-agent", "x-content-type-options",
]);

const PSEUDO_REQUEST = new Set([":status", ":method", ":authority", ":scheme", ":path", ":protocol"]);

function illegalConnectionHeader(name: string, value: string): boolean {
  switch (name) {
    case "connection":
    case "upgrade":
    case "http2-settings":
    case "keep-alive":
    case "proxy-connection":
    case "transfer-encoding":
      return true;
    case "te":
      return value !== "trailers";
    default:
      return false;
  }
}

// node's `buildNgHeaderString`: pseudo-headers first, names lower case, a
// list a field at a time, and the checks on the way.
function headerList(headers: OutgoingHttpHeaders, pseudo: (key: string) => void): string[] {
  const head: string[] = [];
  const rest: string[] = [];
  for (const raw of Object.keys(headers)) {
    const value = headers[raw];
    if (value === undefined || raw === "") continue;
    const key = raw.toLowerCase();
    if (key[0] === ":") {
      pseudo(key);
      head.push(key, Array.isArray(value) ? String(value[0]) : String(value));
      continue;
    }
    const single = SINGLE_VALUE.has(key);
    if (!single) {
      if (!checkIsHttpToken(key)) throw new NodeTypeError("ERR_INVALID_HTTP_TOKEN", `Header name must be a valid HTTP token ["${key}"]`);
    }
    if (Array.isArray(value)) {
      if (value.length === 0) continue;
      for (const v of value) {
        if (!single && illegalConnectionHeader(key, String(v))) {
          throw new NodeTypeError("ERR_HTTP2_INVALID_CONNECTION_HEADERS", `HTTP/1 Connection specific headers are forbidden: "${key}"`);
        }
        rest.push(key, String(v));
      }
    } else {
      const v = String(value);
      if (!single && illegalConnectionHeader(key, v)) {
        throw new NodeTypeError("ERR_HTTP2_INVALID_CONNECTION_HEADERS", `HTTP/1 Connection specific headers are forbidden: "${key}"`);
      }
      rest.push(key, v);
    }
  }
  return head.concat(rest);
}

function anyPseudo(key: string): void {
  if (!PSEUDO_REQUEST.has(key)) throw new NodeTypeError("ERR_HTTP2_INVALID_PSEUDOHEADER", `"${key}" is an invalid pseudoheader or is used incorrectly`);
}

function responsePseudo(key: string): void {
  if (key !== ":status") throw new NodeTypeError("ERR_HTTP2_INVALID_PSEUDOHEADER", `"${key}" is an invalid pseudoheader or is used incorrectly`);
}

function trailerPseudo(key: string): void {
  throw new NodeTypeError("ERR_HTTP2_INVALID_PSEUDOHEADER", `"${key}" is an invalid pseudoheader or is used incorrectly`);
}

// node's `toHeaderObject`.
function headerObject(list: string[]): IncomingHttpHeaders {
  const obj: IncomingHttpHeaders = {};
  for (let n = 0; n < list.length; n += 2) {
    const name = list[n]!;
    const value = list[n + 1]!;
    const existing = obj[name];
    if (existing === undefined) {
      if (name === ":status") obj[name] = Number(value) | 0;
      else if (name === "set-cookie") obj[name] = [value];
      else obj[name] = value;
    } else if (!SINGLE_VALUE.has(name)) {
      if (name === "cookie") obj[name] = `${String(existing)}; ${value}`;
      else if (name === "set-cookie" && Array.isArray(existing)) existing.push(value);
      else obj[name] = `${String(existing)}, ${value}`;
    }
  }
  return obj;
}

class NghttpError extends Error {
  code: string;
  errno: number;
  constructor(integerCode: number, customErrorCode?: string, message?: string) {
    super(message ?? strerror(integerCode));
    this.code = customErrorCode ?? "ERR_HTTP2_ERROR";
    this.errno = integerCode;
  }
}

function streamError(code: number): NodeError {
  const names: { [code: number]: string } = {
    1: "NGHTTP2_PROTOCOL_ERROR", 2: "NGHTTP2_INTERNAL_ERROR", 3: "NGHTTP2_FLOW_CONTROL_ERROR",
    4: "NGHTTP2_SETTINGS_TIMEOUT", 5: "NGHTTP2_STREAM_CLOSED", 6: "NGHTTP2_FRAME_SIZE_ERROR",
    7: "NGHTTP2_REFUSED_STREAM", 8: "NGHTTP2_CANCEL", 9: "NGHTTP2_COMPRESSION_ERROR",
    10: "NGHTTP2_CONNECT_ERROR", 11: "NGHTTP2_ENHANCE_YOUR_CALM", 12: "NGHTTP2_INADEQUATE_SECURITY",
    13: "NGHTTP2_HTTP_1_1_REQUIRED",
  };
  return new NodeError("ERR_HTTP2_STREAM_ERROR", `Stream closed with error code ${names[code] ?? String(code)}`);
}

interface SessionEventMap {
  close: [];
  connect: [session: Http2Session, socket: Socket];
  error: [err: Error];
  frameError: [type: number, code: number, id: number];
  goaway: [errorCode: number, lastStreamID: number, opaqueData?: Buffer];
  localSettings: [settings: Settings];
  remoteSettings: [settings: Settings];
  ping: [payload: Buffer];
  altsvc: [alt: string, origin: string, stream: number];
  origin: [origins: string[]];
  stream: [stream: Http2Stream, headers: IncomingHttpHeaders, flags: number, rawHeaders: string[]];
  timeout: [];
}

export class Http2Session extends EventEmitter<SessionEventMap> {
  #handle: Handle | null;
  #socket: Socket;
  #type: number;
  #streams: Map<number, Http2Stream> = new Map();
  #settingsCallbacks: Array<(err: Error | null, settings: Settings, duration: number) => void> = [];
  #pings: Array<{ start: number; cb: (err: Error | null, duration: number, payload: Buffer) => void }> = [];
  #closed = false;
  #destroyed = false;
  #localSettings: Settings;
  #remoteSettings: Settings | undefined = undefined;
  #goawayCode = NO_ERROR;
  #writeSeq = 0;
  #writes: Map<number, (err?: Error | null) => void> = new Map();
  #timer: ReturnType<typeof setTimeout> | null = null;
  #timeout = 0;
  #busy = false;
  #again = false;
  #dead: Handle | null = null;
  _authority = "";
  _protocol = "https:";
  originSet: string[] | undefined = undefined;

  constructor(type: number, options: SessionOptions & { maxReservedRemoteStreams?: number }, socket: Socket) {
    super();
    this.#type = type;
    this.#socket = socket;
    this.#handle = createHandle(type === constants.NGHTTP2_SESSION_SERVER, options.maxReservedRemoteStreams ?? 200);
    const settings = options.settings ?? {};
    this.#localSettings = { ...getDefaultSettings(), ...settings };
    if (settings.maxHeaderListSize === undefined && settings.maxHeaderSize !== undefined) this.#localSettings.maxHeaderListSize = settings.maxHeaderSize;
    this.#handle.settings(settingPairs(settings));
    this.#settingsCallbacks.push(() => this.emit("localSettings", this.localSettings));
    socket.on("data", (chunk: Buffer) => this._receive(chunk));
    socket.on("error", (err: Error) => this.destroy(err));
    socket.on("end", () => this.#onSocketEnd());
    socket.on("close", () => this.#onSocketClose());
    socket.on("timeout", () => this.emit("timeout"));
    if (socket instanceof tls.TLSSocket) this._protocol = "https:";
    this._flush();
  }

  get type(): number {
    return this.#type;
  }
  get socket(): Socket {
    return this.#socket;
  }
  get closed(): boolean {
    return this.#closed;
  }
  get destroyed(): boolean {
    return this.#destroyed;
  }
  get connecting(): boolean {
    return this.#socket.connecting;
  }
  get encrypted(): boolean {
    return this.#socket instanceof tls.TLSSocket;
  }
  get alpnProtocol(): string | undefined {
    const s = this.#socket;
    if (s instanceof tls.TLSSocket) return s.alpnProtocol || undefined;
    return "h2c";
  }
  get pendingSettingsAck(): boolean {
    return this.#settingsCallbacks.length > 0;
  }
  get localSettings(): Settings {
    const h = this.#handle;
    if (!h) return this.#localSettings;
    return this.#settingsOf((id) => h.localSetting(id));
  }
  get remoteSettings(): Settings {
    if (this.#remoteSettings) return this.#remoteSettings;
    const h = this.#handle;
    if (!h) return getDefaultSettings();
    const s = this.#settingsOf((id) => h.remoteSetting(id));
    this.#remoteSettings = s;
    return s;
  }
  get state(): SessionState {
    const h = this.#handle;
    const at = (i: number): number => (h ? h.state(i) : 0);
    return {
      effectiveLocalWindowSize: at(0),
      effectiveRecvDataLength: at(1),
      nextStreamID: at(2),
      localWindowSize: at(3),
      lastProcStreamID: at(4),
      remoteWindowSize: at(5),
      outboundQueueSize: at(6),
      deflateDynamicTableSize: at(7),
      inflateDynamicTableSize: at(8),
    };
  }

  #settingsOf(read: (id: number) => number): Settings {
    return {
      headerTableSize: read(1),
      enablePush: read(2) !== 0,
      initialWindowSize: read(4),
      maxFrameSize: read(5),
      maxConcurrentStreams: read(3),
      maxHeaderListSize: read(6),
      maxHeaderSize: read(6),
      enableConnectProtocol: read(8) !== 0,
    };
  }

  _handle(): Handle | null {
    return this.#handle;
  }

  _stream(id: number): Http2Stream | undefined {
    return this.#streams.get(id);
  }

  _register(stream: Http2Stream): void {
    this.#streams.set(stream.id, stream);
  }

  _unregister(stream: Http2Stream): void {
    this.#streams.delete(stream.id);
    this._maybeDestroy();
  }

  _queueWrite(id: number, data: Buffer, cb: (err?: Error | null) => void): void {
    const h = this.#handle;
    if (!h) {
      cb(new NodeError("ERR_HTTP2_INVALID_SESSION", "The session has been destroyed"));
      return;
    }
    const seq = ++this.#writeSeq;
    this.#writes.set(seq, cb);
    h.write(id, data, seq);
    this._flush();
  }

  _receive(chunk: Buffer): void {
    const h = this.#handle;
    if (!h || this.#destroyed) return;
    this.#touch();
    this.#busy = true;
    const n = h.receive(
      chunk,
      (id, cat, flags, list) => this.#onHeaders(id, cat, flags, list),
      (id, data) => this.#onData(id, data),
      (type, id, code, data) => this.#onEvent(type, id, code, data),
    );
    this.#busy = false;
    if (this.#released()) return;
    if (n < 0) {
      this.destroy(new NghttpError(n));
      return;
    }
    this._flush();
  }

  // nghttp2 may not be re-entered from its own callbacks, and a program's
  // listener running in one may write, end or destroy: a flush asked for then
  // runs once the call in progress returns, and a session destroyed then is
  // let go of after it.
  _flush(): void {
    if (this.#busy) {
      this.#again = true;
      return;
    }
    this.#busy = true;
    do {
      this.#again = false;
      const h = this.#handle;
      if (!h) break;
      const out = h.send((type, id, code, data) => this.#onEvent(type, id, code, data));
      if (out.length > 0 && !this.#socket.destroyed) this.#socket.write(out);
    } while (this.#again);
    this.#busy = false;
    this.#released();
  }

  #released(): boolean {
    const dead = this.#dead;
    if (!dead) return false;
    this.#dead = null;
    dead.destroy();
    return true;
  }

  #touch(): void {
    if (this.#timer) this.#timer.refresh();
  }

  #onHeaders(id: number, cat: number, flags: number, list: string[]): void {
    if (this.#destroyed) return;
    const end = (flags & FLAG_END_STREAM) !== 0;
    const obj = headerObject(list);
    let stream = this.#streams.get(id);
    if (stream === undefined) {
      const h = this.#handle;
      if (this.#closed || !h) {
        if (h) h.rstStream(id, REFUSED_STREAM);
        return;
      }
      if (this.#type === constants.NGHTTP2_SESSION_SERVER) {
        const s = new ServerHttp2Stream(this, id, obj);
        stream = s;
        this.#streams.set(id, s);
        if (end) s.push(null);
        if (obj[":method"] === "HEAD") s.end();
      } else {
        const s = new ClientHttp2Stream(this, id);
        stream = s;
        this.#streams.set(id, s);
        if (end) s.push(null);
        s.end();
      }
      if (end) stream.endAfterHeaders = true;
      const created = stream;
      process.nextTick(() => this.emit("stream", created, obj, flags, list));
      return;
    }
    const status = obj[":status"];
    let event: string;
    if (cat === HCAT_RESPONSE) {
      event = !end && typeof status === "number" && status >= 100 && status < 200 ? "headers" : "response";
    } else if (cat === HCAT_PUSH_RESPONSE) {
      event = "push";
    } else if (typeof status === "number" && status >= 200) {
      event = "response";
    } else {
      event = end ? "trailers" : "headers";
    }
    const target = stream;
    process.nextTick(() => target.emit(event, obj, flags, list));
    if (event === "response" && end) target.endAfterHeaders = true;
    if (end) target.push(null);
  }

  #onData(id: number, data: Buffer): void {
    const stream = this.#streams.get(id);
    if (stream && !stream.destroyed) {
      stream._didRead = true;
      stream.push(data);
    }
  }

  #onEvent(type: number, id: number, code: number, data: Buffer): void {
    switch (type) {
      case EV_STREAM_END: {
        const stream = this.#streams.get(id);
        if (stream && !stream.destroyed) stream.push(null);
        break;
      }
      case EV_STREAM_CLOSE: {
        const stream = this.#streams.get(id);
        if (stream) stream._onClose(code);
        break;
      }
      case EV_SETTINGS:
        this.#remoteSettings = undefined;
        this.emit("remoteSettings", this.remoteSettings);
        break;
      case EV_SETTINGS_ACK: {
        const cb = this.#settingsCallbacks.shift();
        if (cb) cb(null, this.localSettings, 0);
        break;
      }
      case EV_PING_ACK: {
        const ping = this.#pings.shift();
        if (ping) ping.cb(null, performance.now() - ping.start, Buffer.from(data));
        break;
      }
      case EV_GOAWAY:
        this.#onGoaway(code, id, Buffer.from(data));
        break;
      case EV_RST_STREAM: {
        const stream = this.#streams.get(id);
        if (stream) stream.rstCode = code;
        break;
      }
      case EV_FRAME_ERROR: {
        const stream = this.#streams.get(id);
        const error = data.readInt32BE(0);
        if (stream) stream.emit("frameError", code, error, id);
        else this.emit("frameError", code, error, id);
        break;
      }
      case EV_WRITE_DONE: {
        const cb = this.#writes.get(code);
        if (cb) {
          this.#writes.delete(code);
          cb(null);
        }
        break;
      }
      case EV_WANT_TRAILERS: {
        const stream = this.#streams.get(id);
        if (stream) process.nextTick(() => stream._wantTrailers());
        break;
      }
      case EV_ALTSVC: {
        const at = data.indexOf(0);
        this.emit("altsvc", data.toString("latin1", at + 1), data.toString("latin1", 0, at), id);
        break;
      }
      case EV_ORIGIN:
        this._onOrigin(data.toString("latin1").split("\0").slice(0, code));
        break;
      default:
        break;
    }
  }

  _onOrigin(_origins: string[]): void {}

  #onGoaway(code: number, lastStreamID: number, data: Buffer): void {
    if (this.#destroyed) return;
    const opaque: Buffer | undefined = data.length > 0 ? data : undefined;
    this.emit("goaway", code, lastStreamID, opaque);
    if (code === NO_ERROR) this.close();
    else this.destroy(new NodeError("ERR_HTTP2_SESSION_ERROR", `Session closed with error code ${code}`), code);
  }

  #onSocketEnd(): void {
    if (!this.#destroyed) this.destroy();
  }

  #onSocketClose(): void {
    if (!this.#destroyed) this.destroy();
  }

  settings(settings: Settings, callback?: (err: Error | null, settings: Settings, duration: number) => void): void {
    if (this.#destroyed) throw new NodeError("ERR_HTTP2_INVALID_SESSION", "The session has been destroyed");
    const pairs = settingPairs(settings);
    const h = this.#handle;
    if (!h) return;
    Object.assign(this.#localSettings, settings);
    this.#settingsCallbacks.push((err, s, d) => {
      this.emit("localSettings", s);
      if (callback) callback(err, s, d);
    });
    h.settings(pairs);
    this._flush();
  }

  ping(payload: Buffer | ((err: Error | null, duration: number, payload: Buffer) => void), callback?: (err: Error | null, duration: number, payload: Buffer) => void): boolean {
    if (this.#destroyed) throw new NodeError("ERR_HTTP2_INVALID_SESSION", "The session has been destroyed");
    let data = Buffer.alloc(8);
    let cb = callback;
    if (typeof payload === "function") cb = payload;
    else {
      if (payload.length !== 8) throw new NodeRangeError("ERR_HTTP2_PING_LENGTH", "HTTP2 ping payload must be 8 bytes");
      data = payload;
    }
    if (typeof cb !== "function") throw invalidArgType("callback", "Function", cb);
    const h = this.#handle;
    if (!h) return false;
    this.#pings.push({ start: performance.now(), cb });
    h.ping(data);
    this._flush();
    return true;
  }

  goaway(code = NO_ERROR, lastStreamID = -1, opaqueData?: Uint8Array): void {
    const h = this.#handle;
    if (!h || this.#destroyed) return;
    h.goaway(code, lastStreamID, opaqueData ?? Buffer.alloc(0));
    this._flush();
  }

  setTimeout(msecs: number, callback?: () => void): void {
    if (this.#timer) {
      clearTimeout(this.#timer);
      this.#timer = null;
    }
    this.#timeout = msecs;
    if (callback) this.on("timeout", callback);
    if (msecs > 0) {
      this.#timer = setTimeout(() => this.emit("timeout"), msecs);
      this.#timer.unref();
    }
  }

  get timeout(): number {
    return this.#timeout;
  }

  ref(): void {
    this.#socket.ref();
  }

  unref(): void {
    this.#socket.unref();
  }

  close(callback?: () => void): void {
    if (this.#closed || this.#destroyed) return;
    this.#closed = true;
    if (typeof callback === "function") this.once("close", callback);
    this.goaway();
    this._maybeDestroy();
  }

  _maybeDestroy(): void {
    if (this.#closed && this.#streams.size === 0 && !this.#destroyed) this.destroy();
  }

  destroy(error?: Error | number | null, code?: number): void {
    if (this.#destroyed) return;
    let err: Error | null = null;
    let rst = code ?? NO_ERROR;
    if (typeof error === "number") {
      rst = error;
      err = rst !== NO_ERROR ? new NodeError("ERR_HTTP2_SESSION_ERROR", `Session closed with error code ${rst}`) : null;
    } else if (error) {
      err = error;
      if (code === undefined) rst = INTERNAL_ERROR;
    }
    this.#destroyed = true;
    this.#goawayCode = rst;
    this.setTimeout(0);
    for (const stream of [...this.#streams.values()]) stream.destroy(err ?? undefined);
    this.#streams.clear();
    const h = this.#handle;
    if (h) {
      if (!this.#socket.destroyed) {
        if (rst !== NO_ERROR || !this.#closed) h.goaway(rst, -1, Buffer.alloc(0));
        this._flush();
      }
      this.#handle = null;
      if (this.#busy) this.#dead = h;
      else h.destroy();
    }
    for (const cb of this.#writes.values()) cb(new NodeError("ERR_HTTP2_INVALID_SESSION", "The session has been destroyed"));
    this.#writes.clear();
    const socket = this.#socket;
    const finish = (): void => {
      if (err) this.emit("error", err);
      this.emit("close");
    };
    if (!socket.destroyed) {
      socket.once("close", finish);
      socket.end(() => {
        if (!this.#closed) setImmediate(() => socket.destroy());
      });
      if (this.#closed) socket.resume();
    } else {
      process.nextTick(finish);
    }
  }
}

export class ServerHttp2Session extends Http2Session {
  server: Http2ServerBase;

  constructor(options: ServerOptions, socket: Socket, server: Http2ServerBase) {
    super(constants.NGHTTP2_SESSION_SERVER, options, socket);
    this.server = server;
  }

  altsvc(alt: string, originOrStream?: number | string | URL | { origin: string }): void {
    if (this.destroyed) throw new NodeError("ERR_HTTP2_INVALID_SESSION", "The session has been destroyed");
    let stream = 0;
    let origin = "";
    if (typeof originOrStream === "string") {
      origin = urlOrigin(originOrStream);
      if (origin === "null") throw new NodeTypeError("ERR_HTTP2_ALTSVC_INVALID_ORIGIN", "HTTP/2 ALTSVC frames require a valid origin");
    } else if (typeof originOrStream === "number") {
      if (originOrStream >>> 0 !== originOrStream || originOrStream === 0) {
        throw new NodeRangeError("ERR_OUT_OF_RANGE", `The value of "originOrStream" is out of range. It must be > 0 && < ${2 ** 32}. Received ${originOrStream}`);
      }
      stream = originOrStream;
    } else if (originOrStream !== undefined) {
      origin = originOrStream.origin;
      if (origin === "null" || origin.length === 0) throw new NodeTypeError("ERR_HTTP2_ALTSVC_INVALID_ORIGIN", "HTTP/2 ALTSVC frames require a valid origin");
    }
    if (typeof alt !== "string") throw invalidArgType("alt", "string", alt);
    if (!QUOTED_STRING.test(alt)) throw new NodeTypeError("ERR_INVALID_CHAR", 'Invalid character in alt');
    if (alt.length + origin.length > MAX_ALTSVC) throw new NodeTypeError("ERR_HTTP2_ALTSVC_LENGTH", "HTTP/2 ALTSVC frames are limited to 16382 bytes");
    const h = this._handle();
    if (!h) return;
    h.altsvc(stream, origin, alt);
    this._flush();
  }

  origin(...origins: Array<string | URL | { origin: string }>): void {
    if (this.destroyed) throw new NodeError("ERR_HTTP2_INVALID_SESSION", "The session has been destroyed");
    if (origins.length === 0) return;
    const list: string[] = [];
    let len = 0;
    for (const given of origins) {
      const origin = typeof given === "string" ? urlOrigin(given) : given.origin;
      if (typeof origin !== "string") throw invalidArgType("origin", "string", origin);
      if (origin === "null") throw new NodeTypeError("ERR_HTTP2_INVALID_ORIGIN", "HTTP/2 ORIGIN frames require a valid origin");
      list.push(origin);
      len += origin.length;
    }
    if (len > MAX_ALTSVC) throw new NodeTypeError("ERR_HTTP2_ORIGIN_LENGTH", "HTTP/2 ORIGIN frames are limited to 16382 bytes");
    const h = this._handle();
    if (!h) return;
    h.origin(list);
    this._flush();
  }
}

export class ClientHttp2Session extends Http2Session {
  _connected = false;
  _maxOriginSetSize = 128;
  #originSet: Set<string> | undefined = undefined;

  // node's `initOriginSet`: the origin the connection was made to, before any
  // ORIGIN frame adds to it.
  #origins(): Set<string> {
    let set = this.#originSet;
    if (set === undefined) {
      set = new Set();
      this.#originSet = set;
      const socket = this.socket;
      let host = socket instanceof tls.TLSSocket ? socket.servername : null;
      if (host === null || host === false || host === undefined) {
        host = socket.remoteFamily === "IPv6" ? `[${socket.remoteAddress}]` : String(socket.remoteAddress);
      }
      let url = `https://${host}`;
      if (socket.remotePort != null) url += `:${socket.remotePort}`;
      set.add(urlOrigin(url));
    }
    return set;
  }

  get originSet(): string[] | undefined {
    if (!this.encrypted || this.destroyed) return undefined;
    return [...this.#origins()];
  }

  override _onOrigin(origins: string[]): void {
    if (this.destroyed || !this.encrypted) return;
    const set = this.#origins();
    for (const origin of origins) {
      if (set.size >= this._maxOriginSetSize) {
        this.destroy(new NodeError("ERR_HTTP2_TOO_MANY_ORIGINS", `The server sent more ORIGIN frames than the allowed number of ${this._maxOriginSetSize}`));
        return;
      }
      set.add(origin);
    }
    this.emit("origin", origins);
  }

  constructor(options: ClientSessionOptions, socket: Socket) {
    super(constants.NGHTTP2_SESSION_CLIENT, options, socket);
  }

  request(headers?: OutgoingHttpHeaders, options?: ClientSessionRequestOptions): ClientHttp2Stream {
    if (this.destroyed) throw new NodeError("ERR_HTTP2_INVALID_SESSION", "The session has been destroyed");
    if (this.closed) throw new NodeError("ERR_HTTP2_GOAWAY_SESSION", "New streams cannot be created after receiving a GOAWAY");
    const obj: OutgoingHttpHeaders = { ...headers };
    const o: ClientSessionRequestOptions = { ...options };
    if (obj[":method"] === undefined) obj[":method"] = "GET";
    const method = String(obj[":method"]);
    const connect = method === "CONNECT";
    if (!connect || obj[":protocol"] !== undefined) {
      if (obj[":authority"] === undefined && obj["host"] === undefined) obj[":authority"] = this._authority;
      if (obj[":scheme"] === undefined) obj[":scheme"] = this._protocol.slice(0, -1);
      if (obj[":path"] === undefined) obj[":path"] = "/";
    } else {
      if (obj[":authority"] === undefined) throw new NodeError("ERR_HTTP2_CONNECT_AUTHORITY", ":authority header is required for CONNECT requests");
      if (obj[":scheme"] !== undefined) throw new NodeError("ERR_HTTP2_CONNECT_SCHEME", "The :scheme header is forbidden for CONNECT requests");
      if (obj[":path"] !== undefined) throw new NodeError("ERR_HTTP2_CONNECT_PATH", "The :path header is forbidden for CONNECT requests");
    }
    // node's `isPayloadMeaningless`: a request with no body to send ends its
    // side with its headers unless the program said otherwise.
    if (o.endStream === undefined) o.endStream = method === "DELETE" || method === "GET" || method === "HEAD";
    const list = headerList(obj, anyPseudo);
    const stream = new ClientHttp2Stream(this, 0);
    stream.sentHeaders = obj;
    const start = (): void => {
      const h = this._handle();
      if (!h) return;
      const id = h.request(list, [], !!o.endStream, !!o.waitForTrailers);
      if (id < 0) {
        stream.destroy(new NghttpError(id));
        return;
      }
      stream._attach(id);
      this._register(stream);
      this._flush();
      if (o.endStream) stream.end();
      stream.emit("ready");
    };
    if (!this._connected) this.once("connect", start);
    else start();
    if (o.signal) {
      const signal = o.signal;
      if (signal.aborted) stream.destroy(new NodeError("ABORT_ERR", "The operation was aborted"));
      else signal.addEventListener("abort", () => stream.destroy(new NodeError("ABORT_ERR", "The operation was aborted")), { once: true });
    }
    return stream;
  }
}

// What a listener on a stream takes, by event: a header block's three, a
// chunk, an error, and nothing for the rest that carry nothing.
export type Http2StreamListener<E> = E extends "response" | "headers" | "push" | "trailers"
  ? (headers: IncomingHttpHeaders, flags: number, rawHeaders: string[]) => void
  : E extends "data"
    ? (chunk: string | Buffer) => void
    : E extends "error"
      ? (err: Error) => void
      : E extends "frameError"
        ? (type: number, code: number, id: number) => void
        : E extends "close" | "end" | "finish" | "ready" | "timeout" | "wantTrailers" | "aborted" | "drain" | "pause" | "resume" | "readable" | "continue"
          ? () => void
          : (...args: any[]) => void;

export class Http2Stream extends Duplex<string | Buffer, Buffer> {
  #session: Http2Session;
  #id: number;
  #closed = false;
  #pending = true;
  rstCode: number | undefined = undefined;
  sentHeaders: OutgoingHttpHeaders | undefined = undefined;
  sentInfoHeaders: OutgoingHttpHeaders[] | undefined = undefined;
  sentTrailers: OutgoingHttpHeaders | undefined = undefined;
  endAfterHeaders = false;
  _didRead = false;
  _headersSent = false;
  #timer: ReturnType<typeof setTimeout> | null = null;

  constructor(session: Http2Session, id: number) {
    super({ allowHalfOpen: true, decodeStrings: false, autoDestroy: false });
    this.#session = session;
    this.#id = id;
    if (id > 0) this.#pending = false;
    this.on("end", () => this.#maybeDestroy());
    this.on("finish", () => this.#maybeDestroy());
  }

  get id(): number {
    return this.#id;
  }
  get session(): Http2Session {
    return this.#session;
  }
  get pending(): boolean {
    return this.#pending;
  }
  get closed(): boolean {
    return this.#closed;
  }
  get aborted(): boolean {
    return this.rstCode !== undefined && this.rstCode !== NO_ERROR;
  }
  get headersSent(): boolean {
    return this._headersSent;
  }
  get bufferSize(): number {
    return this.writableLength;
  }
  get state(): StreamState {
    const h = this.#session._handle();
    const at = (i: number): number => (h && this.#id > 0 ? h.streamState(this.#id, i) : 0);
    return { localWindowSize: at(2), state: at(0), localClose: 0, remoteClose: 0, sumDependencyWeight: at(5), weight: at(4) };
  }

  _attach(id: number): void {
    this.#id = id;
    this.#pending = false;
  }

  override _write(chunk: Buffer | string, encoding: BufferEncoding, cb: (err?: Error | null) => void): void {
    const data = typeof chunk === "string" ? Buffer.from(chunk, encoding) : chunk;
    if (this.#pending) {
      this.once("ready", () => this._write(data, encoding, cb));
      return;
    }
    if (this.#timer) this.#timer.refresh();
    this.#session._queueWrite(this.#id, data, cb);
  }

  override _final(cb: (err?: Error | null) => void): void {
    if (this.#pending) {
      this.once("ready", () => this._final(cb));
      return;
    }
    const h = this.#session._handle();
    if (h && !this.#closed) {
      h.end(this.#id);
      this.#session._flush();
    }
    cb();
  }

  override _read(_n: number): void {}

  override on<E extends string | symbol, L extends Http2StreamListener<E>>(ev: E, fn: L): this {
    super.on(ev, fn);
    return this;
  }

  override once<E extends string | symbol, L extends Http2StreamListener<E>>(ev: E, fn: L): this {
    super.once(ev, fn);
    return this;
  }

  override addListener<E extends string | symbol, L extends Http2StreamListener<E>>(ev: E, fn: L): this {
    super.addListener(ev, fn);
    return this;
  }

  override prependListener<E extends string | symbol, L extends Http2StreamListener<E>>(ev: E, fn: L): this {
    super.prependListener(ev, fn);
    return this;
  }

  close(code = NO_ERROR, callback?: () => void): void {
    if (this.#closed) return;
    if (typeof code !== "number") throw invalidArgType("code", "number", code);
    if (callback) this.once("close", callback);
    this.rstCode = code;
    const h = this.#session._handle();
    if (h && this.#id > 0) {
      h.rstStream(this.#id, code);
      this.#session._flush();
    } else {
      this._onClose(code);
    }
  }

  priority(_options: object): void {}

  setTimeout(msecs: number, callback?: () => void): void {
    if (this.#timer) {
      clearTimeout(this.#timer);
      this.#timer = null;
    }
    if (callback) this.on("timeout", callback);
    if (msecs > 0) {
      this.#timer = setTimeout(() => this.emit("timeout"), msecs);
      this.#timer.unref();
    }
  }

  sendTrailers(headers: OutgoingHttpHeaders): void {
    if (this.destroyed || this.#closed) throw new NodeError("ERR_HTTP2_INVALID_STREAM", "The stream has been destroyed");
    if (this.sentTrailers) throw new NodeError("ERR_HTTP2_TRAILERS_ALREADY_SENT", "Trailing headers have already been sent");
    const list = headerList(headers, trailerPseudo);
    this.sentTrailers = headers;
    const h = this.#session._handle();
    if (!h) return;
    h.headers(this.#id, list, [], true);
    this.#session._flush();
  }

  _wantTrailers(): void {
    if (this.listenerCount("wantTrailers") === 0) {
      this.sendTrailers({});
      return;
    }
    this.emit("wantTrailers");
  }

  // node's `onStreamClose`: the stream ends as a readable where it was read
  // cleanly to the end, and is destroyed otherwise.
  _onClose(code: number): void {
    if (this.destroyed) return;
    this.#closed = true;
    if (this.rstCode === undefined) this.rstCode = code;
    if (this.#timer) clearTimeout(this.#timer);
    if (!this.readable || code !== NO_ERROR) {
      this.destroy();
    } else {
      this.once("end", () => this.destroy());
      this.push(null);
      if (this.#session.type === constants.NGHTTP2_SESSION_SERVER && !this._didRead && this.readableFlowing === null) this.resume();
      else this.read(0);
    }
  }

  #maybeDestroy(): void {
    if (this.#closed && !this.readable && (!this.writable || this.writableFinished)) this.destroy();
  }

  override _destroy(err: Error | null, cb: (error?: Error | null) => void): void {
    const session = this.#session;
    const h = session._handle();
    if (!this.#closed) {
      this.#closed = true;
      const code = err ? (this.rstCode ?? INTERNAL_ERROR) : (this.rstCode ?? CANCEL);
      if (this.rstCode === undefined) this.rstCode = code;
      if (h && this.#id > 0) {
        h.rstStream(this.#id, code === NO_ERROR ? CANCEL : code);
        session._flush();
      }
    }
    if (this.#timer) clearTimeout(this.#timer);
    let error = err;
    if (!error && this.rstCode !== undefined && this.rstCode !== NO_ERROR && this.rstCode !== CANCEL) error = streamError(this.rstCode);
    session._unregister(this);
    cb(error);
  }
}

type PushCallback = (err: Error | null, pushStream: ServerHttp2Stream, headers: OutgoingHttpHeaders) => void;

export class ServerHttp2Stream extends Http2Stream {
  #headers: IncomingHttpHeaders;
  #pushAllowed = true;

  constructor(session: Http2Session, id: number, headers: IncomingHttpHeaders) {
    super(session, id);
    this.#headers = headers;
  }

  get pushAllowed(): boolean {
    return this.#pushAllowed && this.session.remoteSettings.enablePush !== false;
  }

  respond(headers?: OutgoingHttpHeaders, options?: ServerStreamResponseOptions): void {
    if (this.destroyed || this.closed) throw new NodeError("ERR_HTTP2_INVALID_STREAM", "The stream has been destroyed");
    if (this.headersSent) throw new NodeError("ERR_HTTP2_HEADERS_SENT", "Response has already been initiated.");
    const obj: OutgoingHttpHeaders = { ...headers };
    const o: ServerStreamResponseOptions = { ...options };
    if (obj[":status"] === undefined) obj[":status"] = 200;
    if (obj["date"] == null && (o.sendDate == null || o.sendDate)) obj["date"] = utcDate();
    const status = Number(obj[":status"]);
    if (status < 200 || status > 599) throw new NodeRangeError("ERR_HTTP2_STATUS_INVALID", `Invalid status code: ${status}`);
    if (status === 101) throw new NodeError("ERR_HTTP2_STATUS_101", "HTTP status code 101 (Switching Protocols) is forbidden in HTTP/2");
    let endStream = !!o.endStream;
    if (status === 204 || status === 205 || status === 304 || this.#headers[":method"] === "HEAD") endStream = true;
    const list = headerList(obj, responsePseudo);
    this._headersSent = true;
    this.sentHeaders = obj;
    const h = this.session._handle();
    if (!h) return;
    const r = h.respond(this.id, list, [], endStream, !!o.waitForTrailers);
    if (r < 0) {
      this.destroy(new NghttpError(r));
      return;
    }
    this.session._flush();
    if (endStream) this.end();
  }

  additionalHeaders(headers: OutgoingHttpHeaders): void {
    if (this.destroyed || this.closed) throw new NodeError("ERR_HTTP2_INVALID_STREAM", "The stream has been destroyed");
    if (this.headersSent) throw new NodeError("ERR_HTTP2_HEADERS_AFTER_RESPOND", "Cannot specify additional headers after response initiated");
    const status = Number(headers[":status"] ?? 0);
    if (status !== 0 && (status < 100 || status >= 200)) throw new NodeRangeError("ERR_HTTP2_INVALID_INFO_STATUS", `Invalid informational status code: ${status}`);
    const list = headerList(headers, responsePseudo);
    (this.sentInfoHeaders ??= []).push(headers);
    const h = this.session._handle();
    if (!h) return;
    h.headers(this.id, list, [], false);
    this.session._flush();
  }

  // node's `prepareResponseHeadersObject` and the payload check both
  // `respondWith` forms make before anything is opened.
  #fileHeaders(headers: OutgoingHttpHeaders | undefined, sendDate: boolean | undefined): OutgoingHttpHeaders {
    if (this.destroyed || this.closed) throw new NodeError("ERR_HTTP2_INVALID_STREAM", "The stream has been destroyed");
    if (this.headersSent) throw new NodeError("ERR_HTTP2_HEADERS_SENT", "Response has already been initiated.");
    const obj: OutgoingHttpHeaders = { ...headers };
    const status = Number(obj[":status"] ?? 0) | 0 || 200;
    obj[":status"] = status;
    if (obj["date"] == null && (sendDate == null || sendDate)) obj["date"] = utcDate();
    if (status < 200 || status > 599) throw new NodeRangeError("ERR_HTTP2_STATUS_INVALID", `Invalid status code: ${status}`);
    if (status === 204 || status === 205 || status === 304 || this.#headers[":method"] === "HEAD") {
      throw new NodeError("ERR_HTTP2_PAYLOAD_FORBIDDEN", `Responses with ${status} status must not have a payload`);
    }
    return obj;
  }

  // node's `processRespondWithFD`: the head, and then the file piped into the
  // stream, `length` bytes from `offset`, or to the end where it is negative.
  #sendFD(fd: number, headers: OutgoingHttpHeaders, offset: number, length: number, waitForTrailers: boolean, owns: boolean): void {
    this.respond(headers, { waitForTrailers, sendDate: false });
    if (length === 0) {
      if (owns) fs.close(fd, () => {});
      this.end();
      return;
    }
    const file = fs.createReadStream("", {
      fd,
      start: offset >= 0 ? offset : undefined,
      end: length > 0 ? Math.max(offset, 0) + length - 1 : undefined,
      autoClose: owns,
    });
    file.on("error", (err: Error) => this.destroy(err));
    file.pipe(this);
  }

  respondWithFD(fd: number, headers?: OutgoingHttpHeaders, options?: ServerStreamFileResponseOptions): void {
    const o: ServerStreamFileResponseOptions = { ...options };
    if (o.offset !== undefined && typeof o.offset !== "number") throw invalidArgValue("options.offset", o.offset);
    if (o.length !== undefined && typeof o.length !== "number") throw invalidArgValue("options.length", o.length);
    if (o.statCheck !== undefined && typeof o.statCheck !== "function") throw invalidArgValue("options.statCheck", o.statCheck);
    if (typeof fd !== "number") throw invalidArgType("fd", ["number", "FileHandle"], fd);
    const obj = this.#fileHeaders(headers, o.sendDate);
    const statOptions = { offset: o.offset ?? 0, length: o.length ?? -1 };
    if (o.statCheck !== undefined) {
      const check = o.statCheck;
      let stat: fs.Stats;
      try {
        stat = fs.fstatSync(fd);
      } catch (err) {
        this.destroy(err as Error);
        return;
      }
      process.nextTick(() => {
        if (this.destroyed || this.closed) {
          this.destroy(new NodeError("ERR_HTTP2_INVALID_STREAM", "The stream has been destroyed"));
          return;
        }
        if (check.call(this, stat, obj, statOptions) === false || this.headersSent) return;
        this.#sendFD(fd, obj, statOptions.offset | 0, statOptions.length | 0, !!o.waitForTrailers, false);
      });
      return;
    }
    this.#sendFD(fd, obj, statOptions.offset, statOptions.length, !!o.waitForTrailers, false);
  }

  respondWithFile(path: string, headers?: OutgoingHttpHeaders, options?: ServerStreamFileResponseOptionsWithError): void {
    const o: ServerStreamFileResponseOptionsWithError = { ...options };
    if (o.offset !== undefined && typeof o.offset !== "number") throw invalidArgValue("options.offset", o.offset);
    if (o.length !== undefined && typeof o.length !== "number") throw invalidArgValue("options.length", o.length);
    if (o.statCheck !== undefined && typeof o.statCheck !== "function") throw invalidArgValue("options.statCheck", o.statCheck);
    const obj = this.#fileHeaders(headers, o.sendDate);
    const fail = (err: NodeJS.ErrnoException): void => {
      if (o.onError) o.onError(err);
      else this.destroy(err);
    };
    fs.open(path, "r", (err, fd) => {
      if (err) {
        fail(err);
        return;
      }
      if (this.destroyed || this.closed) {
        fs.close(fd, () => {});
        return;
      }
      let stat: fs.Stats;
      try {
        stat = fs.fstatSync(fd);
      } catch (e) {
        fs.close(fd, () => {});
        fail(e as NodeJS.ErrnoException);
        return;
      }
      let offset = o.offset;
      let length = o.length;
      if (!stat.isFile()) {
        const directory = stat.isDirectory();
        if (offset !== undefined || length !== undefined || directory) {
          fs.close(fd, () => {});
          fail(directory
            ? new NodeError("ERR_HTTP2_SEND_FILE", "Directories cannot be sent")
            : new NodeError("ERR_HTTP2_SEND_FILE_NOSEEK", "Offset or length can only be specified for regular files"));
          return;
        }
        offset = -1;
        length = -1;
      }
      const statOptions = { offset: offset ?? 0, length: length ?? -1 };
      if ((o.statCheck !== undefined && o.statCheck.call(this, stat, obj, statOptions) === false) || this.headersSent) {
        fs.close(fd, () => {});
        return;
      }
      if (stat.isFile()) {
        statOptions.length = statOptions.length < 0 ? stat.size - statOptions.offset : Math.min(stat.size - statOptions.offset, statOptions.length);
        obj["content-length"] = statOptions.length;
      }
      this.#sendFD(fd, obj, offset === -1 ? -1 : statOptions.offset | 0, statOptions.length | 0, !!o.waitForTrailers, true);
    });
  }

  pushStream(headers: OutgoingHttpHeaders, options: object | PushCallback, callback?: PushCallback): void {
    let given: PushCallback | undefined = callback;
    if (typeof options === "function") given = options as PushCallback;
    if (given === undefined) throw invalidArgType("callback", "Function", given);
    const cb: PushCallback = given;
    if (!this.pushAllowed) throw new NodeError("ERR_HTTP2_PUSH_DISABLED", "HTTP/2 client has disabled push streams");
    const obj: OutgoingHttpHeaders = { ...headers };
    if (obj[":method"] === undefined) obj[":method"] = "GET";
    if (obj[":authority"] === undefined) obj[":authority"] = this.#headers[":authority"];
    if (obj[":scheme"] === undefined) obj[":scheme"] = this.#headers[":scheme"] ?? "https";
    if (obj[":path"] === undefined) obj[":path"] = "/";
    const list = headerList(obj, anyPseudo);
    const h = this.session._handle();
    if (!h) return;
    const id = h.push(this.id, list, []);
    if (id < 0) {
      process.nextTick(() => cb(new NghttpError(id), this, obj));
      return;
    }
    const pushed = new ServerHttp2Stream(this.session, id, obj);
    pushed.#pushAllowed = false;
    this.session._register(pushed);
    pushed.push(null);
    this.session._flush();
    process.nextTick(() => cb(null, pushed, obj));
  }
}

export class ClientHttp2Stream extends Http2Stream {
  constructor(session: Http2Session, id: number) {
    super(session, id);
  }
}

// What a server does with each connection it accepts: the session over it,
// and the session's streams handed on to the server's own `stream` listeners
// and, where a `request` listener waits, as the compatibility pair.
function attachSession(server: Http2ServerBase, options: ServerOptions, socket: Socket): ServerHttp2Session {
  const session = new ServerHttp2Session(options, socket, server);
  session.on("stream", (stream, headers, flags, raw) => {
    if (!(stream instanceof ServerHttp2Stream)) return;
    const wantsRequest = server.listenerCount("request") > 0;
    if (server.listenerCount("stream") === 0 && !wantsRequest) {
      stream.close(REFUSED_STREAM);
      return;
    }
    server.emit("stream", stream, headers, flags, raw);
    if (wantsRequest) {
      const [req, res] = compatRequest(stream, headers, raw);
      if (headers["expect"] === "100-continue" && server.listenerCount("checkContinue") > 0) server.emit("checkContinue", req, res);
      else server.emit("request", req, res);
    }
  });
  session.on("error", (err) => {
    if (server.listenerCount("sessionError") > 0) server.emit("sessionError", err, session);
  });
  session.on("timeout", () => {
    if (server.listenerCount("timeout") > 0) server.emit("timeout", session);
    else session.destroy();
  });
  if (server.timeout) session.setTimeout(server.timeout);
  server._sessions.add(session);
  session.once("close", () => server._sessions.delete(session));
  server.emit("session", session);
  return session;
}

interface ServerEventMap {
  close: [];
  connection: [socket: Socket];
  error: [err: Error];
  listening: [];
  checkContinue: [request: Http2ServerRequest, response: Http2ServerResponse];
  request: [request: Http2ServerRequest, response: Http2ServerResponse];
  session: [session: ServerHttp2Session];
  sessionError: [err: Error, session: ServerHttp2Session];
  stream: [stream: ServerHttp2Stream, headers: IncomingHttpHeaders, flags: number, rawHeaders: string[]];
  timeout: [session: ServerHttp2Session];
  unknownProtocol: [socket: Socket];
  tlsClientError: [err: Error, socket: tls.TLSSocket];
}

// node's `Http2Server` and `Http2SecureServer` are a `net.Server` and a
// `tls.Server` whose events include `request` with HTTP/2's pair rather than
// HTTP/1's. A typed emitter cannot say both, so the listener is a server held
// inside, and these answer for it.
export class Http2ServerBase extends EventEmitter<ServerEventMap> {
  timeout = 0;
  _sessions: Set<ServerHttp2Session> = new Set();
  _options: ServerOptions;
  #server: net.Server;

  constructor(server: net.Server, options: ServerOptions) {
    super();
    this.#server = server;
    this._options = options;
    server.on("listening", () => this.emit("listening"));
    server.on("close", () => this.emit("close"));
    server.on("error", (err) => this.emit("error", err));
    server.on("connection", (socket) => this.emit("connection", socket));
  }

  get listening(): boolean {
    return this.#server.listening;
  }

  get maxConnections(): number | undefined {
    return this.#server.maxConnections;
  }
  set maxConnections(value: number | undefined) {
    this.#server.maxConnections = value;
  }

  listen(port?: number, hostname?: string, backlog?: number, listeningListener?: () => void): this;
  listen(port?: number, hostname?: string, listeningListener?: () => void): this;
  listen(port?: number, backlog?: number, listeningListener?: () => void): this;
  listen(port?: number, listeningListener?: () => void): this;
  listen(path: string, backlog?: number, listeningListener?: () => void): this;
  listen(path: string, listeningListener?: () => void): this;
  listen(options: net.ListenOptions, listeningListener?: () => void): this;
  listen(
    arg0?: number | string | net.ListenOptions | (() => void) | null,
    arg1?: string | number | (() => void),
    arg2?: number | (() => void),
    arg3?: () => void,
  ): this {
    this.#server._listenAny(arg0, arg1, arg2, arg3);
    return this;
  }

  address(): net.AddressInfo | string | null {
    return this.#server.address();
  }

  getConnections(cb: (error: Error | null, count: number) => void): this {
    this.#server.getConnections(cb);
    return this;
  }

  ref(): this {
    this.#server.ref();
    return this;
  }

  unref(): this {
    this.#server.unref();
    return this;
  }

  setTimeout(msecs = 0, callback?: () => void): this {
    this.timeout = msecs;
    if (callback) this.on("timeout", callback);
    return this;
  }

  updateSettings(settings: Settings): void {
    settingPairs(settings);
    this._options = { ...this._options, settings: { ...this._options.settings, ...settings } };
  }

  close(callback?: (err?: Error) => void): this {
    for (const s of this._sessions) s.close();
    this.#server.close(callback);
    return this;
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await new Promise<void>((resolve, reject) => this.close((err) => (err ? reject(err) : resolve())));
  }
}

export class Http2Server extends Http2ServerBase {
  constructor(options: ServerOptions) {
    const inner = new net.Server({ allowHalfOpen: false });
    super(inner, options);
    inner.on("connection", (socket) => attachSession(this, this._options, socket));
  }
}

// The session's half of a secure server's options, as an object of its own:
// the certificate's half is the TLS server's, and kept beside the session's
// it would be a wider layout behind every read of them.
function sessionOptionsOf(o: SecureServerOptions): ServerOptions {
  return {
    maxDeflateDynamicTableSize: o.maxDeflateDynamicTableSize,
    maxSessionMemory: o.maxSessionMemory,
    maxHeaderListPairs: o.maxHeaderListPairs,
    maxOutstandingPings: o.maxOutstandingPings,
    maxSendHeaderBlockLength: o.maxSendHeaderBlockLength,
    paddingStrategy: o.paddingStrategy,
    peerMaxConcurrentStreams: o.peerMaxConcurrentStreams,
    settings: o.settings,
    unknownProtocolTimeout: o.unknownProtocolTimeout,
    allowHTTP1: o.allowHTTP1,
  };
}

export class Http2SecureServer extends Http2ServerBase {
  #tls: tls.Server;

  constructor(options: SecureServerOptions) {
    const inner = new tls.Server(options);
    if (!options.ALPNProtocols) inner.ALPNProtocols = options.allowHTTP1 ? ["h2", "http/1.1"] : ["h2"];
    super(inner, sessionOptionsOf(options));
    this.#tls = inner;
    inner.on("tlsClientError", (err, socket) => this.emit("tlsClientError", err, socket));
    inner.on("secureConnection", (socket) => {
      if (socket.alpnProtocol === "h2") {
        attachSession(this, this._options, socket);
        return;
      }
      if (this.listenerCount("unknownProtocol") > 0) {
        this.emit("unknownProtocol", socket);
        return;
      }
      socket.destroy();
    });
  }

  setSecureContext(options: tls.SecureContextOptions): void {
    this.#tls.setSecureContext(options);
  }

  addContext(servername: string, context: tls.SecureContextOptions | tls.SecureContext): void {
    this.#tls.addContext(servername, context);
  }
}

type RequestHandler = (request: Http2ServerRequest, response: Http2ServerResponse) => void;

export function createServer(options?: ServerOptions | RequestHandler, handler?: RequestHandler): Http2Server {
  let o: ServerOptions = {};
  let onRequest = handler;
  if (typeof options === "function") onRequest = options;
  else if (options) o = options;
  const server = new Http2Server(o);
  if (onRequest) server.on("request", onRequest);
  return server;
}

export function createSecureServer(options?: SecureServerOptions | RequestHandler, handler?: RequestHandler): Http2SecureServer {
  let o: SecureServerOptions = {};
  let onRequest = handler;
  if (typeof options === "function") onRequest = options;
  else if (options) o = options;
  const server = new Http2SecureServer(o);
  if (onRequest) server.on("request", onRequest);
  return server;
}

function connectionFor(url: URL, protocol: string, host: string, port: number, o: SecureClientSessionOptions): Socket {
  const create = o.createConnection;
  if (typeof create === "function") return create(url, o);
  if (protocol === "http:") return net.connect({ port, host });
  return tls.connect({
    port,
    host,
    servername: o.servername ?? (net.isIP(host) ? undefined : host),
    ALPNProtocols: ["h2"],
    ca: o.ca,
    cert: o.cert,
    key: o.key,
    rejectUnauthorized: o.rejectUnauthorized,
    checkServerIdentity: o.checkServerIdentity,
  });
}

export function connect(
  authority: string | URL,
  options?: SecureClientSessionOptions | ((session: ClientHttp2Session, socket: Socket) => void),
  listener?: (session: ClientHttp2Session, socket: Socket) => void,
): ClientHttp2Session {
  let o: SecureClientSessionOptions = {};
  let onConnect = listener;
  if (typeof options === "function") onConnect = options;
  else if (options) o = options;
  const url = typeof authority === "string" ? new URL(authority) : authority;
  const protocol = url.protocol || o.protocol || "https:";
  if (protocol !== "http:" && protocol !== "https:") {
    throw new NodeError("ERR_HTTP2_UNSUPPORTED_PROTOCOL", `protocol "${protocol}" is unsupported.`);
  }
  const port = Number(url.port || (protocol === "http:" ? 80 : 443));
  const host = url.hostname.startsWith("[") ? url.hostname.slice(1, -1) : url.hostname || "localhost";
  const socket = connectionFor(url, protocol, host, port, o);
  const event = protocol === "http:" ? "connect" : "secureConnect";
  const session = new ClientHttp2Session(o, socket);
  if (o.maxOriginSetSize != null) {
    if (typeof o.maxOriginSetSize !== "number" || o.maxOriginSetSize < 0) {
      throw new NodeRangeError("ERR_OUT_OF_RANGE", `The value of "options.maxOriginSetSize" is out of range. It must be >= 0. Received ${o.maxOriginSetSize}`);
    }
    session._maxOriginSetSize = o.maxOriginSetSize;
  }
  session._authority = url.port ? `${host}:${url.port}` : host;
  session._protocol = protocol;
  if (onConnect) session.once("connect", onConnect);
  const ready = (): void => {
    if (socket instanceof tls.TLSSocket && socket.alpnProtocol !== "h2") {
      session.destroy(new NodeError("ERR_HTTP2_ERROR", "Protocol error"));
      return;
    }
    session._connected = true;
    session._flush();
    process.nextTick(() => session.emit("connect", session, socket));
  };
  const waiting = socket.connecting || (socket instanceof tls.TLSSocket && socket.secureConnecting);
  if (!waiting) ready();
  else if (event === "connect") socket.once("connect", ready);
  else socket.once("secureConnect", ready);
  return session;
}

export function performServerHandshake(socket: Socket, options?: ServerOptions): ServerHttp2Session {
  return attachSession(new Http2Server(options ?? {}), options ?? {}, socket);
}
