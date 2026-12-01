// node's `_http_common.js`: the parser every request and response is read
// with, and the token rules both directions write by.
//
// The parser is `tsllvm:internal/http_parser`, node's `HTTPParser` over
// picohttpparser. node registers its callbacks on the binding once; here they
// are this class's methods, handed to each `execute`, so the C handle holds no
// function and the socket that owns a parser is no cycle through C.
import * as binding from "tsllvm:internal/http_parser";
import type { Socket } from "../../net.ts";
import type { ReadableOptions } from "../../stream.ts";
import { IncomingMessage, readStart, readStop } from "./incoming.ts";
import type { OutgoingMessage } from "./outgoing.ts";

export const HTTPParserRequest = 1;
export const HTTPParserResponse = 2;

const MAX_HEADER_PAIRS = 2000;

export const methods: readonly string[] = [
  "ACL", "BIND", "CHECKOUT", "CONNECT", "COPY", "DELETE", "GET", "HEAD", "LINK", "LOCK",
  "M-SEARCH", "MERGE", "MKACTIVITY", "MKCALENDAR", "MKCOL", "MOVE", "NOTIFY", "OPTIONS",
  "PATCH", "POST", "PROPFIND", "PROPPATCH", "PURGE", "PUT", "QUERY", "REBIND", "REPORT",
  "SEARCH", "SOURCE", "SUBSCRIBE", "TRACE", "UNBIND", "UNLINK", "UNLOCK", "UNSUBSCRIBE",
];

export type ParserHandle = ReturnType<typeof binding.create>;

// What the server or the client does with a message whose head has arrived:
// node's `parser.onIncoming`, answering what `kOnHeadersComplete` returns.
export type OnIncoming = (incoming: IncomingMessage, shouldKeepAlive: boolean) => number;

export class HTTPParser {
  handle: ParserHandle;
  socket: Socket | null = null;
  incoming: IncomingMessage | null = null;
  outgoing: OutgoingMessage | null = null;
  onIncoming: OnIncoming | null = null;
  maxHeaderPairs = MAX_HEADER_PAIRS;
  joinDuplicateHeaders = false;
  // The request a client parser reads the answer to, which `HEAD` and
  // `CONNECT` change the reading of.
  type = HTTPParserRequest;
  #onHeaders: () => number;
  #onBody: (chunk: Buffer) => void;
  #onComplete: () => void;
  #incomingOpts: ReadableOptions | null = null;
  #incomingHwm = -1;

  constructor(type: number, maxHeaderSize: number, lenient: boolean) {
    this.type = type;
    this.handle = binding.create(type, maxHeaderSize, lenient ? 3 : 0);
    this.#onHeaders = () => this.#headersComplete();
    this.#onBody = (chunk) => this.#body(chunk);
    this.#onComplete = () => this.#messageComplete();
  }

  initialize(type: number, maxHeaderSize: number, lenient: boolean): void {
    this.type = type;
    this.handle.initialize(type, maxHeaderSize, lenient ? 3 : 0);
  }

  // The bytes consumed, or an error carrying llhttp's code and the bytes
  // parsed before it, which is what `execute` answers in node.
  execute(chunk: Buffer): number | ParseError {
    const n = this.handle.execute(chunk, this.#onHeaders, this.#onBody, this.#onComplete);
    if (n < 0) return parseError(this.handle);
    return n;
  }

  finish(): number | ParseError {
    const n = this.handle.finish(this.#onComplete);
    if (n < 0) return parseError(this.handle);
    return 0;
  }

  // `parserOnHeadersComplete`.
  #headersComplete(): number {
    const h = this.handle;
    const sock = this.socket;
    let opts: ReadableOptions | undefined = undefined;
    if (sock !== null) {
      const hwm = sock.readableHighWaterMark;
      if (this.#incomingOpts === null || this.#incomingHwm !== hwm) {
        this.#incomingOpts = { highWaterMark: hwm };
        this.#incomingHwm = hwm;
      }
      opts = this.#incomingOpts;
    }
    const incoming = new IncomingMessage(sock, opts);
    this.incoming = incoming;
    const major = h.versionMajor;
    const minor = h.versionMinor;
    incoming.httpVersionMajor = major;
    incoming.httpVersionMinor = minor;
    incoming.httpVersion = major === 1 && minor === 1 ? "1.1" : `${major}.${minor}`;
    incoming.joinDuplicateHeaders = this.joinDuplicateHeaders;
    incoming.upgrade = h.upgrade;
    const headers = h.headers;
    let n = headers.length;
    if (this.maxHeaderPairs > 0) n = Math.min(n, this.maxHeaderPairs * 2);
    incoming._addHeaderLines(headers, n);
    if (n === headers.length) incoming._headerFlags = h.headerFlags;
    if (this.type === HTTPParserRequest) {
      incoming.url = h.url;
      incoming.method = h.method;
    } else {
      incoming.statusCode = h.statusCode;
      incoming.statusMessage = h.statusMessage;
    }
    const onIncoming = this.onIncoming;
    return onIncoming ? onIncoming(incoming, h.shouldKeepAlive) : 0;
  }

  // `parserOnBody`.
  #body(chunk: Buffer): void {
    const stream = this.incoming;
    if (stream === null || stream._skipPendingData) return;
    if (!stream._dumped) {
      if (!stream.push(chunk) && this.socket) readStop(this.socket);
    }
  }

  // `parserOnMessageComplete`.
  #messageComplete(): void {
    const stream = this.incoming;
    if (stream !== null && !stream._skipPendingData) {
      stream.complete = true;
      if (this.handle.hasTrailers) {
        const trailers = this.handle.trailers;
        if (trailers.length) stream._addHeaderLines(trailers, trailers.length, true);
      }
      if (stream._dumped && !stream._hasAnyListeners() && stream._readableState.length === 0) {
        stream._readableState._markDumpedEnded();
        if (stream._clearParserOnEnd && this.incoming === stream) this.incoming = null;
      } else {
        stream.push(null);
      }
    }
    if (this.socket) readStart(this.socket);
  }

  close(): void {
    this.socket = null;
    this.incoming = null;
    this.outgoing = null;
    this.onIncoming = null;
  }
}

export class ParseError extends Error {
  code: string;
  reason: string;
  bytesParsed: number;
  rawPacket?: Buffer;
  constructor(code: string, reason: string, bytesParsed: number) {
    super(`Parse Error: ${reason}`);
    this.code = code;
    this.reason = reason;
    this.bytesParsed = bytesParsed;
  }
}

function parseError(h: ParserHandle): ParseError {
  return new ParseError(h.errorCode, h.errorReason, h.consumed);
}

// node's `FreeList` of parsers, which a closed connection gives its parser back
// to rather than letting it go.
const freeParsers: HTTPParser[] = [];
let maxIdleParsers = 1000;

export function allocParser(type: number, maxHeaderSize: number, lenient: boolean): HTTPParser {
  const parser = freeParsers.pop();
  if (parser) {
    parser.initialize(type, maxHeaderSize, lenient);
    return parser;
  }
  return new HTTPParser(type, maxHeaderSize, lenient);
}

export function setMaxIdleHTTPParsers(max: number): void {
  if (typeof max !== "number" || !Number.isInteger(max) || max < 1) {
    throw new RangeError(`The value of "max" is out of range. It must be >= 1. Received ${max}`);
  }
  maxIdleParsers = max;
}

export function freeParser(parser: HTTPParser | null, req?: { parser: HTTPParser | null } | null, socket?: Socket | null): void {
  if (parser) {
    parser.close();
    parser.maxHeaderPairs = MAX_HEADER_PAIRS;
    parser.joinDuplicateHeaders = false;
    if (freeParsers.length < maxIdleParsers) freeParsers.push(parser);
  }
  if (req) req.parser = null;
  if (socket) socket.parser = null;
}

const validTokenChars: readonly boolean[] = (() => {
  const t: boolean[] = [];
  for (let c = 0; c < 256; c++) {
    const ok = (c >= 48 && c <= 57) || (c >= 65 && c <= 90) || (c >= 97 && c <= 122) ||
      "!#$%&'*+-.^_`|~".includes(String.fromCharCode(c));
    t.push(ok);
  }
  return t;
})();

// RFC 7230's token, which a method and a header name are.
export function checkIsHttpToken(val: string): boolean {
  const len = val.length;
  if (len === 0) return false;
  for (let i = 0; i < len; i++) {
    const c = val.charCodeAt(i);
    if ((c >= 97 && c <= 122) || c === 45 || (c >= 65 && c <= 90) || (c >= 48 && c <= 57)) continue;
    if (c > 255 || !validTokenChars[c]) return false;
  }
  return true;
}

// A header value may hold a tab and anything from a space up, but no other
// control character and nothing past latin1. `lenient` is node's relaxed
// rule, which refuses only NUL, CR, LF and what latin1 cannot hold.
export function checkInvalidHeaderChar(val: string, lenient = false): boolean {
  const len = val.length;
  for (let i = 0; i < len; i++) {
    const c = val.charCodeAt(i);
    if (c >= 32 && c <= 126) continue;
    if (c > 255) return true;
    if (lenient ? c === 0 || c === 10 || c === 13 : (c < 32 && c !== 9) || c === 127) return true;
  }
  return false;
}

export function isLenient(): boolean {
  return false;
}
