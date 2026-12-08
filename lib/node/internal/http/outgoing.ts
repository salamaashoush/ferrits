// node's `_http_outgoing.js`: what a response and a request have in common,
// a head built from the headers set on it and a body written after it.
//
// The head goes out with the first write, or with `end` where that is the only
// one, which is then a `Content-Length` rather than chunked: the one-write
// answer most servers give is one `write` on the socket.
import { Stream } from "../../stream.ts";
import type { Socket } from "../../net.ts";
import { NodeError, NodeTypeError, invalidArgType, invalidArgValue } from "../errors.ts";
import { checkInvalidHeaderChar, checkIsHttpToken } from "./common.ts";
import type { IncomingMessage } from "./incoming.ts";
import type { InformationEvent } from "./client.ts";

export type OutgoingHttpHeader = number | string | string[];

export interface OutgoingHttpHeaders extends NodeJS.Dict<OutgoingHttpHeader> {
  accept?: string | string[] | undefined;
  "accept-encoding"?: string | string[] | undefined;
  "accept-language"?: string | string[] | undefined;
  "access-control-allow-origin"?: string | undefined;
  "cache-control"?: string | undefined;
  connection?: string | string[] | undefined;
  "content-disposition"?: string | undefined;
  "content-encoding"?: string | undefined;
  "content-length"?: number | string | undefined;
  "content-type"?: string | undefined;
  cookie?: string | string[] | undefined;
  date?: string | undefined;
  etag?: string | undefined;
  expires?: string | undefined;
  host?: string | undefined;
  "last-modified"?: string | undefined;
  location?: string | undefined;
  "set-cookie"?: string | string[] | undefined;
  "transfer-encoding"?: string | undefined;
  "user-agent"?: string | undefined;
  vary?: string | undefined;
}

type Callback = (err?: Error | null) => void;

// What a listener on a response or a request takes, by event: the family's
// events are disjoint by name, so one map serves `ServerResponse` and
// `ClientRequest` both.
export type OutgoingListener<E> = E extends "response"
  ? (res: IncomingMessage) => void
  : E extends "socket"
    ? (socket: Socket) => void
    : E extends "information"
      ? (info: InformationEvent) => void
      : E extends "upgrade" | "connect"
        ? (res: IncomingMessage, socket: Socket, head: Buffer) => void
        : E extends "error"
          ? (err: Error) => void
          : E extends "close" | "finish" | "prefinish" | "drain" | "timeout" | "continue" | "abort"
            ? () => void
            : (...args: any[]) => void;

interface Pending {
  data: string | Uint8Array;
  encoding: BufferEncoding | undefined;
  callback: Callback | null;
}

interface OutHeader {
  name: string;
  value: OutgoingHttpHeader;
}

const nop = (): void => {};
const crlf = "\r\n";

export function validateHeaderName(name: string, label = "Header name"): void {
  if (typeof name !== "string" || !name || !checkIsHttpToken(name)) {
    throw new NodeTypeError("ERR_INVALID_HTTP_TOKEN", `${label} must be a valid HTTP token ["${name}"]`);
  }
}

export function isValidHeaderName(name: unknown): boolean {
  return typeof name === "string" && checkIsHttpToken(name);
}

export interface HeaderValidationOptions {
  httpValidation?: "strict" | "relaxed";
}

export function isValidHeaderValue(value: OutgoingHttpHeader | undefined, options?: HeaderValidationOptions): boolean {
  let lenient = false;
  if (options !== undefined) {
    const mode = options.httpValidation;
    if (mode === "relaxed") lenient = true;
    else if (mode !== undefined && mode !== "strict") {
      throw invalidArgValue("options.httpValidation", mode, "must be one of: 'strict', 'relaxed'");
    }
  }
  if (value === undefined) return false;
  return !checkInvalidHeaderChar(String(value), lenient);
}

export function validateHeaderValue(name: string, value: OutgoingHttpHeader | undefined): void {
  if (value === undefined) {
    throw new NodeTypeError("ERR_HTTP_INVALID_HEADER_VALUE", `Invalid value "${value}" for header "${name}"`);
  }
  if (typeof value === "string") {
    if (checkInvalidHeaderChar(value)) {
      throw new NodeTypeError("ERR_INVALID_CHAR", `Invalid character in header content ["${name}"]`);
    }
    return;
  }
  if (Array.isArray(value)) {
    for (let i = 0; i < value.length; i++) {
      if (checkInvalidHeaderChar(value[i]!)) {
        throw new NodeTypeError("ERR_INVALID_CHAR", `Invalid character in header content ["${name}"]`);
      }
    }
    return;
  }
  if (checkInvalidHeaderChar(String(value))) {
    throw new NodeTypeError("ERR_INVALID_CHAR", `Invalid character in header content ["${name}"]`);
  }
}

// The `Date` header, made once a second as node's `utcDate` does.
let dateCache: string | null = null;
let dateHeaderCache: string | null = null;
let dateKeepAliveChunkedCache: string | null = null;
let dateKeepAliveTimeout = -1;
let dateKeepAliveMax = -1;
function utcDateHeader(): string {
  if (dateHeaderCache === null) {
    dateCache = new Date().toUTCString();
    dateHeaderCache = "Date: " + dateCache + crlf;
    dateKeepAliveChunkedCache = null;
    setTimeout(() => {
      dateCache = null;
      dateHeaderCache = null;
      dateKeepAliveChunkedCache = null;
    }, 1000 - new Date().getMilliseconds()).unref();
  }
  return dateHeaderCache;
}

let keepAliveHeaderTimeout = -1;
let keepAliveHeaderMax = -1;
let keepAliveHeaderCache = "";
function keepAliveHeader(timeoutMs: number, maxReqs: number): string {
  const seconds = Math.floor(timeoutMs / 1000);
  const max = ~~maxReqs;
  if (seconds !== keepAliveHeaderTimeout || max !== keepAliveHeaderMax) {
    keepAliveHeaderTimeout = seconds;
    keepAliveHeaderMax = max;
    const maxPart = max > 0 ? `, max=${max}` : "";
    keepAliveHeaderCache = `Keep-Alive: timeout=${seconds}${maxPart}\r\n`;
  }
  return keepAliveHeaderCache;
}

function defaultKeepAliveChunkedSuffix(timeoutMs: number, maxReqs: number): string {
  const dateHdr = utcDateHeader();
  const seconds = Math.floor(timeoutMs / 1000);
  const max = ~~maxReqs;
  if (
    dateKeepAliveChunkedCache !== null &&
    seconds === dateKeepAliveTimeout &&
    max === dateKeepAliveMax
  ) {
    return dateKeepAliveChunkedCache;
  }
  dateKeepAliveTimeout = seconds;
  dateKeepAliveMax = max;
  dateKeepAliveChunkedCache =
    dateHdr + "Connection: keep-alive\r\n" + keepAliveHeader(timeoutMs, maxReqs) + "Transfer-Encoding: chunked\r\n\r\n";
  return dateKeepAliveChunkedCache;
}

function byteLength(chunk: string | Uint8Array, encoding: BufferEncoding | undefined): number {
  return typeof chunk === "string" ? Buffer.byteLength(chunk, encoding ?? "utf8") : chunk.byteLength;
}

const reConnClose = /(?:^|\W)close(?:$|\W)/i;
const reTeChunked = /(?:^|\W)chunked(?:$|\W)/i;

interface HeaderState {
  connection: boolean;
  contLen: boolean;
  te: boolean;
  date: boolean;
  expect: boolean;
  trailer: boolean;
  header: string;
}

export class OutgoingMessage extends Stream {
  #outputData: Pending[] | null = null;
  outputSize = 0;
  #writable = true;
  #destroyed = false;
  _last = false;
  chunkedEncoding = false;
  shouldKeepAlive = true;
  maxRequestsOnConnectionReached = false;
  _defaultKeepAlive = true;
  useChunkedEncodingByDefault = true;
  sendDate = false;
  _removedConnection = false;
  _removedContLen = false;
  _removedTE = false;
  strictContentLength = false;
  _contentLength: number | null = null;
  _hasBody = true;
  _trailer = "";
  finished = false;
  _headerSent = false;
  _header: string | null = null;
  _keepAliveTimeout = 0;
  _maxRequestsPerSocket = 0;
  // The socket this message is written to, once it has one.
  #socket: Socket | null = null;
  #corked = 0;
  #chunked: { chunk: string | Uint8Array; encoding: BufferEncoding | undefined; callback: Callback }[] | null = null;
  #chunkedLength = 0;
  #headers: Map<string, OutHeader> | null = null;
  #errored: Error | null = null;
  #highWaterMark: number;
  #bytesWritten = 0;
  #endCallbacks: Callback[] | null = null;
  #needDrain = false;
  #writableFinished = false;
  #flushError: Error | null = null;
  #uniqueHeaders: Set<string> | null = null;
  #rejectNonStandardBodyWrites = false;
  // What the server's request accounting hears as data waits on a socket.
  _onPendingData: ((n: number) => void) | null = null;
  // Server finish hook invoked before emitting `"finish"`, avoiding a per-request
  // EventEmitter Map/Slot allocation and `res -> listener -> res` self-cycle.
  _onServerFinish: ((msg: OutgoingMessage) => void) | null = null;

  _resetServerHooks(): void {
    this._onPendingData = null;
    this._onServerFinish = null;
  }

  _setServerOptions(highWaterMark: number, rejectNonStandardBodyWrites: boolean): void {
    this.#highWaterMark = highWaterMark;
    this.#rejectNonStandardBodyWrites = rejectNonStandardBodyWrites;
  }

  _emitClose(): void {}

  constructor(options?: { highWaterMark?: number; rejectNonStandardBodyWrites?: boolean }) {
    super();
    if (options !== undefined) {
      this.#highWaterMark = options.highWaterMark ?? 16384;
      this.#rejectNonStandardBodyWrites = options.rejectNonStandardBodyWrites ?? false;
    } else {
      this.#highWaterMark = 16384;
      this.#rejectNonStandardBodyWrites = false;
    }
  }

  get outputData(): Pending[] {
    const out = this.#outputData;
    if (out !== null) return out;
    const fresh: Pending[] = [];
    this.#outputData = fresh;
    return fresh;
  }
  set outputData(value: Pending[]) {
    this.#outputData = value;
  }

  get socket(): Socket | null {
    return this.#socket;
  }
  set socket(value: Socket | null) {
    this.#socket = value;
  }
  get connection(): Socket | null {
    return this.#socket;
  }

  override get writable(): boolean {
    return this.#writable;
  }
  override set writable(value: boolean) {
    this.#writable = value;
  }
  override get destroyed(): boolean {
    return this.#destroyed;
  }
  set destroyed(value: boolean) {
    this.#destroyed = value;
  }
  get errored(): Error | null {
    return this.#errored;
  }
  override get closed(): boolean {
    return this.#destroyed;
  }
  get writableFinished(): boolean {
    return this.finished && this.outputSize === 0 && (!this.#socket || this.#socket.writableLength === 0);
  }
  get writableObjectMode(): boolean {
    return false;
  }
  get writableLength(): number {
    return this.outputSize + this.#chunkedLength + (this.#socket ? this.#socket.writableLength : 0);
  }
  get writableHighWaterMark(): number {
    return this.#socket ? this.#socket.writableHighWaterMark : this.#highWaterMark;
  }
  get writableCorked(): number {
    return this.#corked;
  }
  get writableEnded(): boolean {
    return this.finished;
  }
  get writableNeedDrain(): boolean {
    return !this.destroyed && !this.finished && this.#needDrain;
  }
  get headersSent(): boolean {
    return !!this._header;
  }

  override on<E extends string | symbol, L extends OutgoingListener<E>>(ev: E, fn: L): this {
    super.on(ev, fn);
    return this;
  }

  override once<E extends string | symbol, L extends OutgoingListener<E>>(ev: E, fn: L): this {
    super.once(ev, fn);
    return this;
  }

  override addListener<E extends string | symbol, L extends OutgoingListener<E>>(ev: E, fn: L): this {
    super.addListener(ev, fn);
    return this;
  }

  override prependListener<E extends string | symbol, L extends OutgoingListener<E>>(ev: E, fn: L): this {
    super.prependListener(ev, fn);
    return this;
  }

  _setUniqueHeaders(names: readonly string[] | null | undefined): void {
    if (!names) return;
    const set = new Set<string>();
    for (const n of names) set.add(n.toLowerCase());
    this.#uniqueHeaders = set;
  }

  cork(): void {
    this.#corked++;
    if (this.#socket) this.#socket.cork();
  }

  uncork(): void {
    this.#corked--;
    const socket = this.#socket;
    if (!this.#corked && this.#chunked !== null && this.#chunked.length !== 0) {
      const buf = this.#chunked;
      const len = this.#chunkedLength;
      this.#chunked = null;
      this.#chunkedLength = 0;
      if (this.destroyed || socket?.destroyed) {
        const error = this.#errored || socket?.errored || new NodeError("ERR_STREAM_DESTROYED", "Cannot call write after a stream was destroyed");
        for (const w of buf) {
          if (w.callback !== nop) process.nextTick(() => w.callback(error));
        }
      } else {
        this._send(len.toString(16), "latin1", null);
        this._send(crlf, "latin1", null);
        for (const w of buf) this._send(w.chunk, w.encoding, null);
        this._send(crlf, "latin1", (err) => {
          for (const w of buf) w.callback(err);
        });
      }
    }
    socket?.uncork();
    if (this.#needDrain && this.writableLength === 0) {
      this.#needDrain = false;
      if (this._hasAnyListeners()) this.emit("drain");
    }
  }

  setTimeout(msecs: number, callback?: () => void): this {
    if (callback) this.on("timeout", callback);
    if (!this.#socket) {
      this.once("socket", (socket: Socket) => socket.setTimeout(msecs));
    } else {
      this.#socket.setTimeout(msecs);
    }
    return this;
  }

  override destroy(error?: Error | null): this {
    if (this.#destroyed) return this;
    this.#destroyed = true;
    this.#errored = error ?? null;
    this._resetServerHooks();
    if (this.#chunked !== null && this.#chunked.length !== 0) {
      this.#corked = 1;
      this.uncork();
    }
    if (this.#socket) {
      this.#socket.destroy(error ?? undefined);
    } else {
      process.nextTick(() => {
        if (error) this.emit("error", error);
        if (this._hasAnyListeners()) this.emit("close");
      });
    }
    return this;
  }

  // The head goes ahead of the first bytes that are written, in the same
  // write where both are text.
  _send(data: string | Uint8Array, encoding: BufferEncoding | undefined, callback: Callback | null, len?: number): boolean {
    if (!this._headerSent && this._header !== null) {
      const header = this._header;
      if (typeof data === "string" && (encoding === "utf8" || encoding === "latin1" || !encoding)) {
        data = header + data;
      } else {
        this.outputData.unshift({ data: header, encoding: "latin1", callback: null });
        this.outputSize += header.length;
        if (this._onPendingData !== null) this._onPendingData(header.length);
      }
      this._headerSent = true;
    }
    return this._writeRaw(data, encoding, callback, len);
  }

  _writeRaw(data: string | Uint8Array, encoding: BufferEncoding | undefined, callback: Callback | null, _size?: number): boolean {
    const conn = this.#socket;
    if (conn?.destroyed) return false;
    if (conn && conn._httpMessage === this && conn.writable) {
      if (this.#outputData !== null && this.#outputData.length) this._flushOutput(conn);
      return writeTo(conn, data, encoding, callback);
    }
    this.outputData.push({ data, encoding, callback });
    this.outputSize += data.length;
    if (this._onPendingData !== null) this._onPendingData(data.length);
    return this.outputSize < this.#highWaterMark;
  }

  _storeHeader(firstLine: string, headers: OutgoingHttpHeaders | readonly [string, OutgoingHttpHeader][] | readonly string[] | null): void {
    const state: HeaderState = {
      connection: false, contLen: false, te: false, date: false, expect: false, trailer: false, header: firstLine,
    };
    if (headers === null) {
      const own = this.#headers;
      if (own) for (const entry of own.values()) this.#processHeader(state, entry.name, entry.value, false);
    } else if (Array.isArray(headers)) {
      const list = headers as readonly unknown[];
      if (list.length && Array.isArray(list[0])) {
        for (const entry of list as readonly [string, OutgoingHttpHeader][]) this.#processHeader(state, entry[0], entry[1], true);
      } else {
        const flat = list as readonly string[];
        if (flat.length % 2 !== 0) throw invalidArgValue("headers", flat);
        for (let n = 0; n < flat.length; n += 2) this.#processHeader(state, flat[n]!, flat[n + 1]!, true);
      }
    } else {
      const record = headers as OutgoingHttpHeaders;
      for (const key of Object.keys(record)) {
        const value = record[key];
        this.#processHeader(state, key, value as OutgoingHttpHeader, true);
      }
    }
    let header = state.header;
    if (
      this.sendDate &&
      !state.date &&
      !this._removedConnection &&
      !state.connection &&
      this.shouldKeepAlive &&
      this.useChunkedEncodingByDefault &&
      !this.maxRequestsOnConnectionReached &&
      this._keepAliveTimeout &&
      this._defaultKeepAlive &&
      !state.contLen &&
      !state.te &&
      this._hasBody &&
      typeof this._contentLength !== "number" &&
      !this._removedTE &&
      !this.chunkedEncoding &&
      !state.expect
    ) {
      this.chunkedEncoding = true;
      this._header = header + defaultKeepAliveChunkedSuffix(this._keepAliveTimeout, this._maxRequestsPerSocket);
      this._headerSent = false;
      return;
    }
    if (this.sendDate && !state.date) header += utcDateHeader();
    if (this.chunkedEncoding && (this.statusCodeForHead() === 204 || this.statusCodeForHead() === 304)) {
      this.chunkedEncoding = false;
      this.shouldKeepAlive = false;
    }
    if (this._removedConnection) {
      this._last = !this.shouldKeepAlive;
    } else if (!state.connection) {
      const shouldSendKeepAlive = this.shouldKeepAlive && (state.contLen || this.useChunkedEncodingByDefault || this.hasAgent());
      if (shouldSendKeepAlive && this.maxRequestsOnConnectionReached) {
        header += "Connection: close\r\n";
      } else if (shouldSendKeepAlive) {
        header += "Connection: keep-alive\r\n";
        if (this._keepAliveTimeout && this._defaultKeepAlive) {
          header += keepAliveHeader(this._keepAliveTimeout, this._maxRequestsPerSocket);
        }
      } else {
        this._last = true;
        header += "Connection: close\r\n";
      }
    }
    if (!state.contLen && !state.te) {
      if (!this._hasBody) {
        this.chunkedEncoding = false;
      } else if (!this.useChunkedEncodingByDefault) {
        this._last = true;
      } else if (!state.trailer && !this._removedContLen && typeof this._contentLength === "number") {
        header += "Content-Length: " + this._contentLength + crlf;
      } else if (!this._removedTE) {
        header += "Transfer-Encoding: chunked\r\n";
        this.chunkedEncoding = true;
      } else {
        this._last = true;
      }
    }
    if (this.chunkedEncoding !== true && state.trailer) {
      throw new NodeError("ERR_HTTP_TRAILER_INVALID", "Trailers are invalid with this transfer encoding");
    }
    this._header = header + crlf;
    this._headerSent = false;
    if (state.expect) this._send("", "latin1", null);
  }

  // The status a response's head carries, which decides that a 204 or a 304
  // is not chunked; a request has none.
  statusCodeForHead(): number {
    return 0;
  }

  // Whether a request goes through an agent, which keeps the connection open
  // whatever the framing.
  hasAgent(): boolean {
    return false;
  }

  #processHeader(state: HeaderState, key: string, value: OutgoingHttpHeader, validate: boolean): void {
    if (validate) validateHeaderName(key);
    if (Array.isArray(value)) {
      const unique = this.#uniqueHeaders?.has(key.toLowerCase()) ?? false;
      if ((value.length < 2 || key.toLowerCase() !== "cookie") && !unique) {
        for (const v of value) this.#storeHeader(state, key, v, validate);
        return;
      }
      this.#storeHeader(state, key, value.join("; "), validate);
      return;
    }
    this.#storeHeader(state, key, typeof value === "string" ? value : String(value), validate);
  }

  _hasHeaders(): boolean {
    return this.#headers !== null && this.#headers.size > 0;
  }

  #storeHeader(state: HeaderState, key: string, value: string, validate: boolean): void {
    if (validate && checkInvalidHeaderChar(value)) {
      throw new NodeTypeError("ERR_INVALID_CHAR", `Invalid character in header content ["${key}"]`);
    }
    state.header = `${state.header}${key}: ${value}\r\n`;
    const len = key.length;
    if (len !== 4 && len !== 6 && len !== 7 && len !== 10 && len !== 14 && len !== 17) return;
    switch (key.toLowerCase()) {
      case "connection":
        state.connection = true;
        this._removedConnection = false;
        if (reConnClose.test(value)) this._last = true;
        else this.shouldKeepAlive = true;
        break;
      case "transfer-encoding":
        state.te = true;
        this._removedTE = false;
        if (reTeChunked.test(value)) this.chunkedEncoding = true;
        break;
      case "content-length":
        state.contLen = true;
        this._contentLength = +value;
        this._removedContLen = false;
        break;
      case "date":
        state.date = true;
        break;
      case "expect":
        state.expect = true;
        break;
      case "trailer":
        state.trailer = true;
        break;
      case "keep-alive":
        this._defaultKeepAlive = false;
        break;
    }
  }

  setHeader(name: string, value: OutgoingHttpHeader | readonly string[]): this {
    if (this._header) throw headersSentError("set");
    validateHeaderName(name);
    validateHeaderValue(name, value as OutgoingHttpHeader);
    this.#headers ??= new Map();
    this.#headers.set(name.toLowerCase(), { name, value: value as OutgoingHttpHeader });
    return this;
  }

  setHeaders(headers: Headers | Map<string, OutgoingHttpHeader>): this {
    if (this._header) throw headersSentError("set");
    if (!(headers instanceof Map) && !(headers instanceof Headers)) {
      throw invalidArgType("headers", ["Headers", "Map"], headers);
    }
    const cookies: string[] = [];
    if (headers instanceof Map) {
      for (const [key, value] of headers) {
        if (key === "set-cookie") {
          if (Array.isArray(value)) cookies.push(...value);
          else cookies.push(String(value));
          continue;
        }
        this.setHeader(key, value);
      }
    } else {
      for (const [key, value] of headers) {
        if (key === "set-cookie") {
          cookies.push(value);
          continue;
        }
        this.setHeader(key, value);
      }
    }
    if (cookies.length) this.setHeader("set-cookie", cookies);
    return this;
  }

  appendHeader(name: string, value: OutgoingHttpHeader | readonly string[]): this {
    if (this._header) throw headersSentError("append");
    validateHeaderName(name);
    validateHeaderValue(name, value as OutgoingHttpHeader);
    const field = name.toLowerCase();
    this.#headers ??= new Map();
    const had = this.#headers.get(field);
    if (!had) {
      this.#headers.set(field, { name, value: value as OutgoingHttpHeader });
      return this;
    }
    const existing = Array.isArray(had.value) ? had.value : [String(had.value)];
    const more = Array.isArray(value) ? (value as readonly string[]) : [String(value)];
    had.value = existing.concat(more);
    return this;
  }

  getHeader(name: string): OutgoingHttpHeader | undefined {
    if (typeof name !== "string") throw invalidArgType("name", "string", name);
    return this.#headers?.get(name.toLowerCase())?.value;
  }

  getHeaderNames(): string[] {
    return this.#headers ? [...this.#headers.keys()] : [];
  }

  getRawHeaderNames(): string[] {
    if (!this.#headers) return [];
    const out: string[] = [];
    for (const entry of this.#headers.values()) out.push(entry.name);
    return out;
  }

  getHeaders(): OutgoingHttpHeaders {
    const ret: OutgoingHttpHeaders = {};
    if (this.#headers) {
      for (const [key, entry] of this.#headers) ret[key] = entry.value;
    }
    return ret;
  }

  hasHeader(name: string): boolean {
    if (typeof name !== "string") throw invalidArgType("name", "string", name);
    return !!this.#headers?.has(name.toLowerCase());
  }

  removeHeader(name: string): void {
    if (typeof name !== "string") throw invalidArgType("name", "string", name);
    if (this._header) throw headersSentError("remove");
    const key = name.toLowerCase();
    switch (key) {
      case "connection":
        this._removedConnection = true;
        break;
      case "content-length":
        this._removedContLen = true;
        break;
      case "transfer-encoding":
        this._removedTE = true;
        break;
      case "date":
        this.sendDate = false;
        break;
    }
    this.#headers?.delete(key);
  }

  _implicitHeader(): void {
    throw new NodeError("ERR_METHOD_NOT_IMPLEMENTED", "The _implicitHeader() method is not implemented");
  }

  override write(chunk: string | Uint8Array, encoding?: BufferEncoding | Callback, callback?: Callback): boolean {
    if (typeof encoding === "function") {
      callback = encoding;
      encoding = undefined;
    }
    const ret = this.#write(chunk, encoding, callback, false);
    if (!ret) this.#needDrain = true;
    return ret;
  }

  #write(chunk: string | Uint8Array, encoding: BufferEncoding | undefined, callback: Callback | undefined, fromEnd: boolean): boolean {
    const cb: Callback = callback ?? nop;
    if (chunk === null) throw new NodeTypeError("ERR_STREAM_NULL_VALUES", "May not write null values to stream");
    if (typeof chunk !== "string" && !(chunk instanceof Uint8Array)) {
      throw invalidArgType("chunk", ["string", "Buffer", "Uint8Array"], chunk);
    }
    let err: Error | null = null;
    if (this.finished) err = new NodeError("ERR_STREAM_WRITE_AFTER_END", "write after end");
    else if (this.destroyed) err = new NodeError("ERR_STREAM_DESTROYED", "Cannot call write after a stream was destroyed");
    if (err) {
      if (!this.destroyed) this.#onError(err, cb);
      else process.nextTick(() => cb(err));
      return false;
    }
    let len: number | undefined;
    if (this.strictContentLength) {
      len = byteLength(chunk, encoding);
      if (this.#strict() && (fromEnd ? this.#bytesWritten + len !== this._contentLength : this.#bytesWritten + len > (this._contentLength ?? 0))) {
        throw new NodeError("ERR_HTTP_CONTENT_LENGTH_MISMATCH", `Response body's content-length of ${len + this.#bytesWritten} byte(s) does not match the content-length of ${this._contentLength} byte(s) set in header`);
      }
      this.#bytesWritten += len;
    }
    if (!this._header) {
      if (fromEnd) {
        len ??= byteLength(chunk, encoding);
        this._contentLength = len;
      }
      this._implicitHeader();
    }
    if (!this._hasBody) {
      if (this.#rejectNonStandardBodyWrites) {
        throw new NodeError("ERR_HTTP_BODY_NOT_ALLOWED", "Adding content for this request method or response status is not allowed.");
      }
      process.nextTick(() => cb());
      return true;
    }
    if (this.chunkedEncoding && typeof chunk === "string" && encoding && !Buffer.isEncoding(encoding)) {
      throw new NodeTypeError("ERR_UNKNOWN_ENCODING", `Unknown encoding: ${encoding}`);
    }
    const socket = this.#socket;
    if (!fromEnd && socket && !socket.writableCorked) {
      this.cork();
      process.nextTick(() => {
        if (this.#corked) this.uncork();
      });
    }
    if (this.chunkedEncoding && chunk.length !== 0) {
      len ??= byteLength(chunk, encoding);
      if (this.#corked) {
        (this.#chunked ??= []).push({ chunk, encoding, callback: cb });
        this.#chunkedLength += len;
        return this.writableLength < this.writableHighWaterMark;
      }
      this._send(len.toString(16), "latin1", null);
      this._send(crlf, "latin1", null);
      this._send(chunk, encoding, null, len);
      return this._send(crlf, "latin1", cb);
    }
    if (this.chunkedEncoding && this.#corked && this.#chunked !== null && this.#chunked.length !== 0) {
      this.#chunked.push({ chunk, encoding, callback: cb });
      return this.writableLength < this.writableHighWaterMark;
    }
    return this._send(chunk, encoding, cb, len);
  }

  #strict(): boolean {
    return this.strictContentLength && this._contentLength != null && this._hasBody && !this._removedContLen && !this.chunkedEncoding && !this.hasHeader("transfer-encoding");
  }

  #onError(err: Error, callback: Callback): void {
    if (this.destroyed) return;
    process.nextTick(() => {
      callback(err);
      this.emit("error", err);
    });
  }

  addTrailers(headers: OutgoingHttpHeaders | readonly [string, string][]): void {
    this._trailer = "";
    const entries: [string, string][] = Array.isArray(headers)
      ? (headers as readonly [string, string][]).map(([k, v]) => [k, v])
      : Object.keys(headers).map((k) => [k, String((headers as OutgoingHttpHeaders)[k])]);
    for (const [field, value] of entries) {
      if (typeof field !== "string" || !field || !checkIsHttpToken(field)) {
        throw new NodeTypeError("ERR_INVALID_HTTP_TOKEN", `Trailer name must be a valid HTTP token ["${field}"]`);
      }
      if (checkInvalidHeaderChar(value)) {
        throw new NodeTypeError("ERR_INVALID_CHAR", `Invalid character in trailer content ["${field}"]`);
      }
      this._trailer += field + ": " + value + crlf;
    }
  }

  override end(chunk?: string | Uint8Array | Callback | null, encoding?: BufferEncoding | Callback, callback?: Callback): this {
    let data: string | Uint8Array | null = null;
    let enc: BufferEncoding | undefined;
    if (typeof chunk === "function") {
      callback = chunk;
    } else {
      data = chunk ?? null;
      if (typeof encoding === "function") callback = encoding;
      else enc = encoding;
    }
    let finishCallback: Callback | null = null;
    const socket = this.#socket;
    if (
      typeof data === "string"
      && !this.finished
      && !this.destroyed
      && !this.strictContentLength
      && !this._headerSent
      && (this.#outputData === null || this.#outputData.length === 0)
      && (this.#chunked === null || this.#chunked.length === 0)
      && socket !== null
      && socket._httpMessage === this
      && socket.writable
    ) {
      const isLatin1 = enc === "latin1" || enc === "binary";
      const isUtf8 = !enc || enc === "utf8" || enc === "utf-8";
      if (isLatin1 || isUtf8) {
        let len = -1;
        if (this._header === null) {
          len = isLatin1 ? data.length : byteLength(data, enc);
          this._contentLength = len;
          this._implicitHeader();
        }
        if (this._header !== null && this._hasBody) {
          if (this._trailer === "" && (len < 0 || isLatin1 || len === data.length)) {
            const status = socket._writeHttpDirectSync(this._header, data, this.chunkedEncoding, isLatin1);
            if (status !== 1) {
              if (callback) this.#queueEndCallback(callback);
              this._headerSent = true;
              this.#bytesWritten += data.length;
              this.finished = true;
              if (status === 0) {
                scheduleOutgoingFinish(this);
              } else if (status === 2) {
                socket._attachDirectPending((err) => this._completeFinish(err));
              } else {
                socket._failDirect(status, (err) => this._completeFinish(err));
              }
              this._finish();
              return this;
            }
          }
          if (len < 0) len = isLatin1 ? data.length : byteLength(data, enc);
          if (isLatin1 || len === data.length) {
            const payload = this.chunkedEncoding
              ? (len > 0
                  ? (this._trailer === ""
                      ? `${this._header}${len.toString(16)}\r\n${data}\r\n0\r\n\r\n`
                      : `${this._header}${len.toString(16)}\r\n${data}\r\n0\r\n${this._trailer}\r\n`)
                  : `${this._header}0\r\n${this._trailer}\r\n`)
              : this._header + data;
            if (callback) this.#queueEndCallback(callback);
            this._headerSent = true;
            this.#bytesWritten += len;
            this.finished = true;
            const status = socket._writeDirectSync(payload, true);
            if (status === 0) {
              scheduleOutgoingFinish(this);
            } else if (status === 2) {
              socket._attachDirectPending((err) => this._completeFinish(err));
            } else if (status < 0) {
              socket._failDirect(status, (err) => this._completeFinish(err));
            } else {
              writeTo(socket, payload, "latin1", (err) => this._completeFinish(err));
            }
            this._finish();
            return this;
          }
        }
      }
    }
    if (data) {
      if (this.finished) {
        this.#onError(new NodeError("ERR_STREAM_WRITE_AFTER_END", "write after end"), callback ?? nop);
        return this;
      }
      socket?.cork();
      if (this.#prepareFinalChunk(data, enc)) {
        if (callback) {
          this.#queueEndCallback(callback);
          callback = undefined;
        }
        finishCallback = (err) => this.#onFinish(err);
      }
      this.#write(data, enc, finishCallback ?? undefined, true);
    } else if (this.finished) {
      if (callback) this.#queueEndCallback(callback);
      return this;
    } else if (!this._header) {
      socket?.cork();
      this._contentLength = 0;
      this._implicitHeader();
    }
    if (callback) this.#queueEndCallback(callback);
    if (this.#strict() && this.#bytesWritten !== this._contentLength) {
      throw new NodeError("ERR_HTTP_CONTENT_LENGTH_MISMATCH", `Response body's content-length of ${this.#bytesWritten} byte(s) does not match the content-length of ${this._contentLength} byte(s) set in header`);
    }
    if (this.#chunked !== null && this.#chunked.length !== 0) {
      this.#socket?.cork();
      this.#corked = 1;
      this.uncork();
    }
    if (finishCallback === null) {
      const done: Callback = (err) => this.#onFinish(err);
      if (this._hasBody && this.chunkedEncoding) {
        this._send("0\r\n" + this._trailer + crlf, "latin1", done);
      } else if (!this._headerSent || this.writableLength || data) {
        this._send("", "latin1", done);
      } else {
        process.nextTick(() => done());
      }
    }
    if (this.#socket) {
      this.#socket.uncork();
    }
    this.#corked = 1;
    this.uncork();
    this.finished = true;
    if ((this.#outputData === null || this.#outputData.length === 0) && this.#socket && this.#socket._httpMessage === this) this._finish();
    return this;
  }

  #prepareFinalChunk(chunk: string | Uint8Array, encoding: BufferEncoding | undefined): boolean {
    if (this.destroyed || this.strictContentLength) return false;
    if (!this._header) {
      this._contentLength = byteLength(chunk, encoding);
      this._implicitHeader();
    }
    return !!this._header && this._hasBody && !this.chunkedEncoding;
  }

  #queueEndCallback(callback: Callback): void {
    if (this.#writableFinished) {
      callback(new NodeError("ERR_STREAM_ALREADY_FINISHED", "Cannot call end after a stream was finished"));
      return;
    }
    if (this.#flushError !== null) {
      const e = this.#flushError;
      process.nextTick(() => callback(e));
      return;
    }
    (this.#endCallbacks ??= []).push(callback);
  }

  _completeFinish(err?: Error | null): void {
    this.#onFinish(err);
  }

  #onFinish(err?: Error | null): void {
    const socket = this.#socket;
    if (err || this.#errored || socket?.errored) {
      this.#flushError = err ?? this.#errored ?? socket?.errored ?? new NodeError("ERR_STREAM_DESTROYED", "Cannot call end after a stream was destroyed");
      this.#flushEndCallbacks(this.#flushError);
      return;
    }
    this.#writableFinished = true;
    this.#flushEndCallbacks(null);
    const hook = this._onServerFinish;
    if (hook !== null) {
      this._onServerFinish = null;
      hook(this);
    }
    if (this._hasAnyListeners()) this.emit("finish");
  }

  #flushEndCallbacks(err: Error | null): void {
    const callbacks = this.#endCallbacks;
    this.#endCallbacks = null;
    if (!callbacks) return;
    for (const cb of callbacks) cb(err);
  }

  _finish(): void {
    if (this._hasAnyListeners()) this.emit("prefinish");
  }

  // What waited for a socket goes out once it has one.
  _flush(): void {
    const socket = this.#socket;
    if (socket?.writable) {
      const ret = this._flushOutput(socket);
      if (this.finished) this._finish();
      else if (this.#needDrain && ret !== false) {
        this.#needDrain = false;
        if (this._hasAnyListeners()) this.emit("drain");
      }
    }
  }

  _flushOutput(socket: Socket): boolean | undefined {
    const output = this.#outputData;
    if (output === null || output.length <= 0) return undefined;
    socket.cork();
    let ret: boolean | undefined;
    for (const p of output) ret = writeTo(socket, p.data, p.encoding, p.callback);
    socket.uncork();
    this.#outputData = null;
    if (this._onPendingData !== null) this._onPendingData(-this.outputSize);
    this.outputSize = 0;
    return ret;
  }

  flushHeaders(): void {
    if (!this._header) this._implicitHeader();
    this._send("", "latin1", null);
  }

  override pipe<T extends NodeJS.WritableStream>(_destination: T): T {
    this.emit("error", new NodeError("ERR_STREAM_CANNOT_PIPE", "Cannot pipe, not readable"));
    return _destination;
  }
}

// A pending write on the socket, with the encoding where it has one.
function writeTo(socket: Socket, data: string | Uint8Array, encoding: BufferEncoding | undefined, callback: Callback | null): boolean {
  const cb = callback ?? undefined;
  if (typeof data !== "string") return socket.write(data, cb);
  if (encoding) return socket.write(data, encoding, cb);
  return socket.write(data, cb);
}

const pendingFinish: OutgoingMessage[] = [];
let pendingFinishHead = 0;
let finishScheduled = false;

function flushOutgoingFinish(): void {
  finishScheduled = false;
  try {
    while (pendingFinishHead < pendingFinish.length) {
      const msg = pendingFinish[pendingFinishHead++]!;
      if (pendingFinishHead === pendingFinish.length) {
        pendingFinish.length = 0;
        pendingFinishHead = 0;
      }
      msg._completeFinish(null);
    }
  } finally {
    if (pendingFinishHead < pendingFinish.length && !finishScheduled) {
      finishScheduled = true;
      process.nextTick(flushOutgoingFinish);
    }
  }
}

function scheduleOutgoingFinish(msg: OutgoingMessage): void {
  pendingFinish.push(msg);
  if (!finishScheduled) {
    finishScheduled = true;
    process.nextTick(flushOutgoingFinish);
  }
}

function headersSentError(action: string): NodeError {
  return new NodeError("ERR_HTTP_HEADERS_SENT", `Cannot ${action} headers after they are sent to the client`);
}
