// node's `_http_incoming.js`: a request a server read, or a response a client
// did, as the `Readable` its body is.
//
// The headers are kept as the raw list the parser handed over and made into
// the object on first read, as node does, so a handler that never looks at
// them pays for one array.
import { Readable, finished } from "../../stream.ts";
import type { ReadableOptions } from "../../stream.ts";
import type { Socket } from "../../net.ts";

export interface IncomingHttpHeaders extends NodeJS.Dict<string | string[]> {
  accept?: string | undefined;
  "accept-encoding"?: string | undefined;
  "accept-language"?: string | undefined;
  "accept-ranges"?: string | undefined;
  "access-control-allow-origin"?: string | undefined;
  age?: string | undefined;
  allow?: string | undefined;
  authorization?: string | undefined;
  "cache-control"?: string | undefined;
  connection?: string | undefined;
  "content-disposition"?: string | undefined;
  "content-encoding"?: string | undefined;
  "content-language"?: string | undefined;
  "content-length"?: string | undefined;
  "content-location"?: string | undefined;
  "content-range"?: string | undefined;
  "content-type"?: string | undefined;
  cookie?: string | undefined;
  date?: string | undefined;
  etag?: string | undefined;
  expect?: string | undefined;
  expires?: string | undefined;
  forwarded?: string | undefined;
  from?: string | undefined;
  host?: string | undefined;
  "if-match"?: string | undefined;
  "if-modified-since"?: string | undefined;
  "if-none-match"?: string | undefined;
  "if-unmodified-since"?: string | undefined;
  "last-modified"?: string | undefined;
  location?: string | undefined;
  origin?: string | undefined;
  pragma?: string | undefined;
  "proxy-authenticate"?: string | undefined;
  "proxy-authorization"?: string | undefined;
  range?: string | undefined;
  referer?: string | undefined;
  "retry-after"?: string | undefined;
  "sec-websocket-accept"?: string | undefined;
  "sec-websocket-extensions"?: string | undefined;
  "sec-websocket-key"?: string | undefined;
  "sec-websocket-protocol"?: string | undefined;
  "sec-websocket-version"?: string | undefined;
  "set-cookie"?: string[] | undefined;
  "transfer-encoding"?: string | undefined;
  upgrade?: string | undefined;
  "user-agent"?: string | undefined;
  vary?: string | undefined;
  via?: string | undefined;
  warning?: string | undefined;
  "www-authenticate"?: string | undefined;
}

export interface IncomingHttpStatusHeader {
  ":status"?: number | undefined;
}

export function readStart(socket: Socket | null): void {
  if (socket && !socket._paused && socket.readable) socket.resume();
}

export function readStop(socket: Socket | null): void {
  if (socket) socket.pause();
}

// How a second value of a field is kept, by node's `matchKnownFields`: joined
// with a comma, joined with a semicolon (`cookie`), collected (`set-cookie`),
// or dropped in favour of the first, which is every field whose second value
// would be a mistake.
const JOIN = 0;
const DROP = 1;
const COOKIE = 2;
const SET_COOKIE = 3;

const knownFields: Map<string, number> = new Map([
  ["age", DROP], ["host", DROP], ["from", DROP], ["etag", DROP], ["server", DROP],
  ["referer", DROP], ["expires", DROP], ["location", DROP], ["user-agent", DROP],
  ["retry-after", DROP], ["content-type", DROP], ["max-forwards", DROP],
  ["authorization", DROP], ["last-modified", DROP], ["content-length", DROP],
  ["if-modified-since", DROP], ["proxy-authorization", DROP], ["if-unmodified-since", DROP],
  ["cookie", COOKIE], ["set-cookie", SET_COOKIE],
]);

// `name` against a lower-case ASCII `lower`, ignoring case and allocating
// nothing.
function sameLower(name: string, lower: string): boolean {
  if (name.length !== lower.length) return false;
  for (let i = 0; i < name.length; i++) {
    let c = name.charCodeAt(i);
    if (c >= 65 && c <= 90) c += 32;
    if (c !== lower.charCodeAt(i)) return false;
  }
  return true;
}

export class IncomingMessage extends Readable<Buffer> {
  // node's declarations say a `Socket`, and node sets it to `null` where a
  // kept-alive socket goes back to its agent: held as what it is, read as
  // what the declarations say.
  #socket: Socket | null;
  #headers: IncomingHttpHeaders | null = null;
  #headersCount = 0;
  #rawHeaders: string[] | null = null;
  #trailers: NodeJS.Dict<string> | null = null;
  #trailersCount = 0;
  #rawTrailers: string[] | null = null;
  _headerFlags = -1;
  joinDuplicateHeaders = false;
  aborted = false;
  upgrade = false;
  url = "";
  method: string | undefined = undefined;
  statusCode: number | undefined = undefined;
  statusMessage: string | undefined = undefined;
  httpVersionMajor = 1;
  httpVersionMinor = 1;
  httpVersion = "1.1";
  complete = false;
  _consuming = false;
  _dumped = false;
  _clearParserOnEnd = false;
  // A response the client has given up on, whose body the parser drops.
  _skipPendingData = false;
  // The request a client's response answers.
  req: unknown = null;
  #abortController: AbortController | null = null;

  constructor(socket: Socket | null, streamOpts?: ReadableOptions) {
    super(streamOpts);
    if (streamOpts === undefined && socket !== null) {
      this._readableState.highWaterMark = socket.readableHighWaterMark;
    }
    this._readableState.readingMore = true;
    this.#socket = socket;
  }

  get signal(): AbortSignal {
    if (!this.#abortController) {
      this.#abortController = new AbortController();
      if (this.aborted || (this.destroyed && !this.complete)) {
        this.#abortController.abort();
      } else {
        this.once("close", () => {
          if (!this.complete && this.#abortController && !this.#abortController.signal.aborted) {
            this.#abortController.abort();
          }
        });
      }
    }
    return this.#abortController.signal;
  }

  get rawHeaders(): string[] {
    if (this.#rawHeaders === null) this.#rawHeaders = [];
    return this.#rawHeaders;
  }
  set rawHeaders(value: string[]) {
    this.#rawHeaders = value;
    this._headerFlags = -1;
  }

  get rawTrailers(): string[] {
    if (this.#rawTrailers === null) this.#rawTrailers = [];
    return this.#rawTrailers;
  }
  set rawTrailers(value: string[]) {
    this.#rawTrailers = value;
  }

  get socket(): Socket {
    return this.#socket as Socket;
  }
  set socket(value: Socket | null) {
    this.#socket = value;
  }

  get connection(): Socket {
    return this.socket;
  }
  set connection(value: Socket) {
    this.socket = value;
  }

  get client(): Socket {
    return this.socket;
  }

  get headers(): IncomingHttpHeaders {
    if (!this.#headers) {
      const dst: IncomingHttpHeaders = {};
      this.#headers = dst;
      const src = this.rawHeaders;
      for (let n = 0; n < this.#headersCount; n += 2) this.#addHeaderLine(src[n]!, src[n + 1]!, dst);
    }
    return this.#headers;
  }
  set headers(value: IncomingHttpHeaders) {
    this.#headers = value;
  }

  // Whether the message named a header, read off the raw list where `headers`
  // is not built yet: the server asks this of every request, and a handler
  // that never reads `headers` should not pay for the record.
  _hasHeader(lower: string): boolean {
    if (this.#headers) return this.#headers[lower] !== undefined;
    if (this._headerFlags >= 0) {
      if (lower === "host") return (this._headerFlags & 1) !== 0;
      if (lower === "expect") return (this._headerFlags & 2) !== 0;
    }
    const src = this.#rawHeaders;
    if (src === null) return false;
    for (let n = 0; n < this.#headersCount; n += 2) {
      if (sameLower(src[n]!, lower)) return true;
    }
    return false;
  }

  get headersDistinct(): NodeJS.Dict<string[]> {
    const dst: NodeJS.Dict<string[]> = Object.create(null);
    const src = this.rawHeaders;
    for (let n = 0; n < this.#headersCount; n += 2) addDistinct(src[n]!, src[n + 1]!, dst);
    return dst;
  }

  get trailers(): NodeJS.Dict<string> {
    if (!this.#trailers) {
      const dst: NodeJS.Dict<string> = Object.create(null);
      this.#trailers = dst;
      const src = this.rawTrailers;
      for (let n = 0; n < this.#trailersCount; n += 2) addTrailerLine(src[n]!, src[n + 1]!, dst);
    }
    return this.#trailers;
  }
  set trailers(value: NodeJS.Dict<string>) {
    this.#trailers = value;
  }

  get trailersDistinct(): NodeJS.Dict<string[]> {
    const dst: NodeJS.Dict<string[]> = Object.create(null);
    const src = this.rawTrailers;
    for (let n = 0; n < this.#trailersCount; n += 2) addDistinct(src[n]!, src[n + 1]!, dst);
    return dst;
  }

  setTimeout(msecs: number, callback?: () => void): this {
    if (callback) this.on("timeout", callback);
    this.socket.setTimeout(msecs);
    return this;
  }

  override _read(_n: number): void {
    if (!this._consuming) {
      this._readableState.readingMore = false;
      this._consuming = true;
    }
    if (this.socket.readable) readStart(this.socket);
  }

  override _destroy(err: Error | null, cb: (error?: Error | null) => void): void {
    if (!this.readableEnded || !this.complete) {
      this.aborted = true;
      this.emit("aborted");
    }
    const socket = this.#socket;
    if (socket && !socket.destroyed && this.aborted) {
      socket.destroy(err ?? undefined);
      const cleanup = finished(socket, (e?: Error | null) => {
        let reason: Error | null | undefined = e;
        if (reason && (reason as NodeJS.ErrnoException).code === "ERR_STREAM_PREMATURE_CLOSE") reason = null;
        cleanup();
        process.nextTick(() => onError(this, reason || err, cb));
      });
    } else if (err == null && !this.aborted) {
      // A message read whole and destroyed cleanly finishes now, as node's
      // does: `close` still follows a tick later, and with no error there is
      // no listener the deferral could have been waiting for.
      cb();
    } else {
      process.nextTick(() => onError(this, err, cb));
    }
  }

  // The parser's list, which is the trailers once the message is complete.
  _addHeaderLines(headers: string[], n: number, trailers = false): void {
    if (!headers.length) return;
    if (trailers || this.complete) {
      this.#rawTrailers = headers;
      this.#trailersCount = n;
      const dest = this.#trailers;
      if (dest) for (let i = 0; i < n; i += 2) addTrailerLine(headers[i]!, headers[i + 1]!, dest);
    } else {
      this.#rawHeaders = headers;
      this.#headersCount = n;
      const dest = this.#headers;
      if (dest) for (let i = 0; i < n; i += 2) this.#addHeaderLine(headers[i]!, headers[i + 1]!, dest);
    }
  }

  _addHeaderLine(field: string, value: string, dest: NodeJS.Dict<string | string[]>): void {
    this.#addHeaderLine(field, value, dest);
  }

  #addHeaderLine(field: string, value: string, dest: NodeJS.Dict<string | string[]>): void {
    const name = field.toLowerCase();
    const rule = knownFields.get(name) ?? JOIN;
    const had = dest[name];
    if (rule === SET_COOKIE) {
      if (Array.isArray(had)) had.push(value);
      else dest[name] = [value];
    } else if (rule === JOIN || rule === COOKIE) {
      if (typeof had === "string") dest[name] = had + (rule === JOIN ? ", " : "; ") + value;
      else dest[name] = value;
    } else if (this.joinDuplicateHeaders) {
      if (had === undefined) dest[name] = value;
      else dest[name] = `${had}, ${value}`;
    } else if (had === undefined) {
      dest[name] = value;
    }
  }

  // Reading the rest of a body nobody will, so the connection can carry on.
  _dump(): void {
    if (!this._dumped) {
      this._dumped = true;
      if (!this._hasAnyListeners() && this._readableState.length === 0) {
        if (this.complete) this._readableState._markDumpedEnded();
        return;
      }
      this.removeAllListeners("data");
      this.resume();
    }
  }
}

// A trailer's second value joins the first, the one rule `NodeJS.Dict<string>`
// can hold.
function addTrailerLine(field: string, value: string, dest: NodeJS.Dict<string>): void {
  const name = field.toLowerCase();
  const had = dest[name];
  dest[name] = had === undefined ? value : `${had}, ${value}`;
}

function addDistinct(field: string, value: string, dest: NodeJS.Dict<string[]>): void {
  const name = field.toLowerCase();
  const had = dest[name];
  if (had) had.push(value);
  else dest[name] = [value];
}

function onError(self: IncomingMessage, error: Error | null | undefined, cb: (error?: Error | null) => void): void {
  if (self.listenerCount("error") === 0) cb();
  else cb(error);
}
