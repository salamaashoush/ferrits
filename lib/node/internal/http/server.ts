// node's `_http_server.js`: `http.Server`, a `net.Server` whose connections
// are read through a parser, and `ServerResponse`.
//
// A connection's requests are answered in the order they arrived, which
// pipelining needs: a response made while another is still being written
// waits for the socket, and a socket whose answers have backed up past its
// high-water mark stops being read until they drain.
import * as uv from "ferrits:internal/uv";
import * as net from "../../net.ts";
import type { Socket } from "../../net.ts";
import { NodeError, NodeRangeError, NodeTypeError, invalidArgType, invalidArgValue } from "../errors.ts";
import { HTTPParser, HTTPParserRequest, ParseError, allocParser, checkInvalidHeaderChar, freeParser } from "./common.ts";
import { IncomingMessage } from "./incoming.ts";
import { OutgoingMessage, validateHeaderName, validateHeaderValue, type OutgoingHttpHeader, type OutgoingHttpHeaders } from "./outgoing.ts";
import { accept as acceptUpgrade, chain as chainUpgrade } from "ferrits:internal/ws_upgrade";

export const STATUS_CODES: { [code: number]: string | undefined } = {
  100: "Continue", 101: "Switching Protocols", 102: "Processing", 103: "Early Hints",
  200: "OK", 201: "Created", 202: "Accepted", 203: "Non-Authoritative Information", 204: "No Content",
  205: "Reset Content", 206: "Partial Content", 207: "Multi-Status", 208: "Already Reported", 226: "IM Used",
  300: "Multiple Choices", 301: "Moved Permanently", 302: "Found", 303: "See Other", 304: "Not Modified",
  305: "Use Proxy", 307: "Temporary Redirect", 308: "Permanent Redirect",
  400: "Bad Request", 401: "Unauthorized", 402: "Payment Required", 403: "Forbidden", 404: "Not Found",
  405: "Method Not Allowed", 406: "Not Acceptable", 407: "Proxy Authentication Required", 408: "Request Timeout",
  409: "Conflict", 410: "Gone", 411: "Length Required", 412: "Precondition Failed", 413: "Payload Too Large",
  414: "URI Too Long", 415: "Unsupported Media Type", 416: "Range Not Satisfiable", 417: "Expectation Failed",
  418: "I'm a Teapot", 421: "Misdirected Request", 422: "Unprocessable Entity", 423: "Locked",
  424: "Failed Dependency", 425: "Too Early", 426: "Upgrade Required", 428: "Precondition Required",
  429: "Too Many Requests", 431: "Request Header Fields Too Large", 451: "Unavailable For Legal Reasons",
  500: "Internal Server Error", 501: "Not Implemented", 502: "Bad Gateway", 503: "Service Unavailable",
  504: "Gateway Timeout", 505: "HTTP Version Not Supported", 506: "Variant Also Negotiates",
  507: "Insufficient Storage", 508: "Loop Detected", 509: "Bandwidth Limit Exceeded", 510: "Not Extended",
  511: "Network Authentication Required",
};

const continueExpression = /(?:^|\W)100-continue(?:$|\W)/i;
const chunkExpression = /(?:^|\W)chunked(?:$|\W)/i;

export class ServerResponse extends OutgoingMessage {
  statusCode = 200;
  statusMessage: string | undefined = undefined;
  req: IncomingMessage;
  _sent100 = false;
  _expect_continue = false;
  #closed = false;

  constructor(req: IncomingMessage, options?: { highWaterMark?: number; rejectNonStandardBodyWrites?: boolean }) {
    super(options);
    if (req.method === "HEAD") this._hasBody = false;
    this.req = req;
    this.sendDate = true;
    if (req.httpVersionMajor < 1 || req.httpVersionMinor < 1) {
      this.useChunkedEncodingByDefault = chunkExpression.test(String(req.headers.te ?? ""));
      this.shouldKeepAlive = false;
    }
  }

  override statusCodeForHead(): number {
    return this.statusCode;
  }

  override _emitClose(): void {
    if (this.#closed) return;
    this.#closed = true;
    if (this._hasAnyListeners()) this.emit("close");
  }

  override get closed(): boolean {
    return this.#closed;
  }

  #onSocketClose: (() => void) | null = null;

  _assignServerSocket(socket: Socket): void {
    if (socket._httpMessage) throw new NodeError("ERR_HTTP_SOCKET_ASSIGNED", "ServerResponse has an already assigned socket");
    socket._httpMessage = this;
    this.socket = socket;
    if (this._hasAnyListeners()) this.emit("socket", socket);
    if (this.outputSize !== 0 || this.finished || this.writableNeedDrain) this._flush();
  }

  assignSocket(socket: Socket): void {
    if (socket._httpMessage) throw new NodeError("ERR_HTTP_SOCKET_ASSIGNED", "ServerResponse has an already assigned socket");
    socket._httpMessage = this;
    const onClose = (): void => this._emitClose();
    this.#onSocketClose = onClose;
    socket.on("close", onClose);
    this.socket = socket;
    if (this._hasAnyListeners()) this.emit("socket", socket);
    this._flush();
  }

  detachSocket(socket: Socket): void {
    const onClose = this.#onSocketClose;
    if (onClose !== null) {
      this.#onSocketClose = null;
      socket.removeListener("close", onClose);
    }
    socket._httpMessage = null;
    this.socket = null;
  }

  writeContinue(cb?: () => void): void {
    this.writeInformation(100, null, cb);
    this._sent100 = true;
  }

  writeProcessing(cb?: () => void): void {
    this.writeInformation(102, null, cb);
  }

  writeEarlyHints(hints: Record<string, string | string[]>, cb?: () => void): void {
    if (typeof hints !== "object" || hints === null) throw invalidArgType("hints", "object", hints);
    const given = hints.link;
    if (given === undefined) return;
    const link = linkHeaderValue(given);
    if (link.length === 0) return;
    if (checkInvalidHeaderChar(link)) throw new NodeTypeError("ERR_INVALID_CHAR", `Invalid character in header content ["Link"]`);
    const headers: [string, string][] = [["Link", link]];
    for (const key of Object.keys(hints)) {
      if (key !== "link") headers.push([key, String(hints[key])]);
    }
    this.writeInformation(103, headers, cb);
  }

  writeInformation(statusCode: number, headers?: OutgoingHttpHeaders | readonly [string, string][] | null, cb?: () => void): void {
    if (this._header) throw new NodeError("ERR_HTTP_HEADERS_SENT", "Cannot write headers after they are sent to the client");
    if (!Number.isInteger(statusCode) || statusCode < 100 || statusCode > 199) {
      throw new NodeRangeError("ERR_OUT_OF_RANGE", `The value of "statusCode" is out of range. It must be >= 100 && <= 199. Received ${statusCode}`);
    }
    if (statusCode === 101) throw new NodeRangeError("ERR_HTTP_INVALID_STATUS_CODE", `Invalid status code: ${statusCode}`);
    let head = `HTTP/1.1 ${statusCode} ${STATUS_CODES[statusCode] || "unknown"}\r\n`;
    if (headers != null) {
      if (Array.isArray(headers)) {
        for (const [name, value] of headers as readonly [string, string][]) head += informationHeader(name, value);
      } else {
        const record = headers as OutgoingHttpHeaders;
        for (const key of Object.keys(record)) head += informationHeader(key, String(record[key]));
      }
    }
    head += "\r\n";
    this._writeRaw(head, "ascii", cb ?? null);
  }

  override _implicitHeader(): void {
    this.writeHead(this.statusCode);
  }

  writeHead(statusCode: number, reason?: string | OutgoingHttpHeaders | OutgoingHttpHeader[], obj?: OutgoingHttpHeaders | OutgoingHttpHeader[]): this {
    if (this._header) throw new NodeError("ERR_HTTP_HEADERS_SENT", "Cannot write headers after they are sent to the client");
    const original = statusCode;
    statusCode |= 0;
    if (statusCode < 100 || statusCode > 999) {
      throw new NodeRangeError("ERR_HTTP_INVALID_STATUS_CODE", `Invalid status code: ${original}`);
    }
    let headers: OutgoingHttpHeaders | OutgoingHttpHeader[] | undefined = obj;
    let checkStatusMsg = true;
    if (typeof reason === "string") {
      this.statusMessage = reason;
    } else {
      if (!this.statusMessage) {
        this.statusMessage = statusCode === 200 ? "OK" : (STATUS_CODES[statusCode] || "unknown");
        checkStatusMsg = false;
      }
      headers ??= reason;
    }
    this.statusCode = statusCode;
    let toStore: OutgoingHttpHeaders | readonly string[] | null;
    if (this._hasHeaders()) {
      if (Array.isArray(headers)) {
        const flat = headers as string[];
        if (flat.length % 2 !== 0) throw invalidArgValue("headers", flat);
        for (let n = 0; n < flat.length; n += 2) this.removeHeader(flat[n]!);
        for (let n = 0; n < flat.length; n += 2) if (flat[n]) this.appendHeader(flat[n]!, flat[n + 1]!);
      } else if (headers) {
        const record = headers as OutgoingHttpHeaders;
        for (const k of Object.keys(record)) if (k) this.setHeader(k, record[k] as OutgoingHttpHeader);
      }
      toStore = null;
    } else if (headers) {
      toStore = Array.isArray(headers) ? (headers as string[]) : (headers as OutgoingHttpHeaders);
    } else {
      toStore = null;
    }
    if (checkStatusMsg && checkInvalidHeaderChar(this.statusMessage)) throw new NodeTypeError("ERR_INVALID_CHAR", "Invalid character in statusMessage");
    const statusLine = statusCode === 200 && this.statusMessage === "OK"
      ? "HTTP/1.1 200 OK\r\n"
      : `HTTP/1.1 ${statusCode} ${this.statusMessage}\r\n`;
    if (statusCode === 204 || statusCode === 304 || (statusCode >= 100 && statusCode <= 199)) this._hasBody = false;
    if (this._expect_continue && !this._sent100) this.shouldKeepAlive = false;
    this._storeHeader(statusLine, toStore);
    return this;
  }

  writeHeader(statusCode: number, reason?: string | OutgoingHttpHeaders, obj?: OutgoingHttpHeaders): this {
    return this.writeHead(statusCode, reason, obj);
  }
}


export interface ServerOptions {
  requestTimeout?: number | undefined;
  headersTimeout?: number | undefined;
  keepAliveTimeout?: number | undefined;
  keepAliveTimeoutBuffer?: number | undefined;
  connectionsCheckingInterval?: number | undefined;
  highWaterMark?: number | undefined;
  insecureHTTPParser?: boolean | undefined;
  joinDuplicateHeaders?: boolean | undefined;
  maxHeaderSize?: number | undefined;
  noDelay?: boolean | undefined;
  requireHostHeader?: boolean | undefined;
  keepAlive?: boolean | undefined;
  keepAliveInitialDelay?: number | undefined;
  uniqueHeaders?: Array<string | string[]> | undefined;
  rejectNonStandardBodyWrites?: boolean | undefined;
  shouldUpgradeCallback?: ((request: IncomingMessage) => boolean) | undefined;
}

export type RequestListener = (req: IncomingMessage, res: ServerResponse) => void;

interface ConnectionState {
  outgoing: ServerResponse[];
  incoming: IncomingMessage[];
  outgoingData: number;
  requestsCount: number;
  keepAliveTimeoutSet: boolean;
  onData: (d: Buffer) => void;
  onEnd: () => void;
  onClose: () => void;
  onDrain: () => void;
  onPendingData: (delta: number) => void;
  onResFinish: (msg: OutgoingMessage) => void;
  // When this connection's current request began, which the headers and
  // request timeouts are measured from; zero while it is idle.
  headersStarted: number;
  headersDone: boolean;
}


const badRequestResponse = "HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n";
const requestTimeoutResponse = "HTTP/1.1 408 Request Timeout\r\nConnection: close\r\n\r\n";
const requestHeaderFieldsTooLargeResponse = "HTTP/1.1 431 Request Header Fields Too Large\r\nConnection: close\r\n\r\n";

function validateTimeoutOption(value: number | undefined, name: string, fallback: number): number {
  if (value === undefined) return fallback;
  if (typeof value !== "number" || !Number.isInteger(value) || value < 0) {
    throw new NodeRangeError("ERR_OUT_OF_RANGE", `The value of "${name}" is out of range. It must be >= 0 && <= 9007199254740991. Received ${value}`);
  }
  return value;
}

// What `storeHTTPOptions` puts on a server: node keeps these as the server's
// own properties, which a program reads and assigns, and `https.Server` has
// the same set over a `tls.Server`.
export interface HttpServerSettings {
  timeout: number;
  maxHeadersCount: number | null;
  maxRequestsPerSocket: number;
  httpAllowHalfOpen: boolean;
  maxHeaderSize: number | undefined;
  insecureHTTPParser: boolean | undefined;
  requestTimeout: number;
  headersTimeout: number;
  keepAliveTimeout: number;
  keepAliveTimeoutBuffer: number;
  connectionsCheckingInterval: number;
  requireHostHeader: boolean;
  joinDuplicateHeaders: boolean | undefined;
  rejectNonStandardBodyWrites: boolean;
  shouldUpgradeCallback: (request: IncomingMessage) => boolean;
}

// node's `storeHTTPOptions`.
export function storeHTTPOptions(server: net.Server, settings: HttpServerSettings, o: ServerOptions): void {
  if (o.maxHeaderSize !== undefined && (!Number.isInteger(o.maxHeaderSize) || o.maxHeaderSize < 0)) {
    throw new NodeRangeError("ERR_OUT_OF_RANGE", `The value of "maxHeaderSize" is out of range. It must be >= 0 && <= 9007199254740991. Received ${o.maxHeaderSize}`);
  }
  settings.timeout = 0;
  settings.maxHeadersCount = null;
  settings.maxRequestsPerSocket = 0;
  settings.httpAllowHalfOpen = false;
  settings.maxHeaderSize = o.maxHeaderSize;
  settings.insecureHTTPParser = o.insecureHTTPParser;
  settings.requestTimeout = validateTimeoutOption(o.requestTimeout, "requestTimeout", 300_000);
  settings.headersTimeout = validateTimeoutOption(o.headersTimeout, "headersTimeout", Math.min(60_000, settings.requestTimeout));
  if (settings.requestTimeout > 0 && settings.headersTimeout > 0 && settings.headersTimeout > settings.requestTimeout) {
    throw new NodeRangeError("ERR_OUT_OF_RANGE", `The value of "headersTimeout" is out of range. It must be <= requestTimeout. Received ${o.headersTimeout}`);
  }
  settings.keepAliveTimeout = validateTimeoutOption(o.keepAliveTimeout, "keepAliveTimeout", 65_000);
  settings.keepAliveTimeoutBuffer = validateTimeoutOption(o.keepAliveTimeoutBuffer, "keepAliveTimeoutBuffer", 1000);
  settings.connectionsCheckingInterval = validateTimeoutOption(o.connectionsCheckingInterval, "connectionsCheckingInterval", 30_000);
  settings.requireHostHeader = o.requireHostHeader ?? true;
  settings.joinDuplicateHeaders = o.joinDuplicateHeaders;
  settings.rejectNonStandardBodyWrites = o.rejectNonStandardBodyWrites ?? false;
  settings.shouldUpgradeCallback = o.shouldUpgradeCallback ?? (() => server.listenerCount("upgrade") > 0);
}

// node's `_connectionListener` and everything under it: a server's
// connections read through a parser, whether they arrived plain or through
// TLS. The server is what hears the events and the settings are its own.
export class HttpServerCore {
  #server: net.Server;
  #settings: HttpServerSettings;
  #uniqueHeaders: string[] | null;
  #connections: Set<Socket> = new Set();
  #states: Map<Socket, ConnectionState> = new Map();
  #checking: ReturnType<typeof setInterval> | null = null;
  #ws: WebSocketServer | null = null;

  constructor(server: net.Server, settings: HttpServerSettings, o: ServerOptions) {
    this.#server = server;
    this.#settings = settings;
    this.#uniqueHeaders = parseUniqueHeaders(o.uniqueHeaders);
    server.on("listening", () => this.#setupConnectionsTracking());
  }

  closeAllConnections(): void {
    for (const socket of [...this.#connections]) socket.destroy();
  }

  // `new WebSocketServer({ server })`: the first over this server takes its
  // `upgrade` event, and each after it is chained behind, so the handshake
  // is offered to them in the order they were made.
  wsAttach(ws: WebSocketServer): void {
    const head = this.#ws;
    if (head) {
      chainUpgrade(head, ws);
      return;
    }
    this.#ws = ws;
    this.#server.on("upgrade", (req, socket, bodyHead) => {
      const handle = socket._handle;
      const taken = handle ? acceptUpgrade(ws, handle, req.method ?? "GET", req.url, req.rawHeaders, bodyHead) : 400;
      if (taken === 1) {
        socket._takeHandle();
        socket.destroy();
      } else {
        socket.end("HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n");
      }
    });
  }

  closeIdleConnections(): void {
    for (const socket of [...this.#connections]) {
      const state = this.#states.get(socket);
      if (state && state.incoming.length === 0 && !socket._httpMessage) socket.destroy();
    }
  }

  preClose(): void {
    this.closeIdleConnections();
    if (this.#checking) {
      clearInterval(this.#checking);
      this.#checking = null;
    }
  }

  #setupConnectionsTracking(): void {
    if (this.#checking) clearInterval(this.#checking);
    if (this.#settings.connectionsCheckingInterval > 0) {
      this.#checking = setInterval(() => this.#checkConnections(), this.#settings.connectionsCheckingInterval);
      this.#checking.unref();
    }
  }

  #checkConnections(): void {
    const s = this.#settings;
    const headersTimeout = Number.isFinite(s.headersTimeout) && s.headersTimeout >= 0 ? s.headersTimeout : 0;
    const requestTimeout = Number.isFinite(s.requestTimeout) && s.requestTimeout >= 0 ? s.requestTimeout : 0;
    if (headersTimeout === 0 && requestTimeout === 0) return;
    const now = uv.now();
    for (const [socket, state] of this.#states) {
      if (!state.headersStarted) continue;
      const elapsed = now - state.headersStarted;
      if ((!state.headersDone && headersTimeout > 0 && elapsed > headersTimeout) || (requestTimeout > 0 && elapsed > requestTimeout)) {
        state.headersStarted = 0;
        socket.destroy(new NodeError("ERR_HTTP_REQUEST_TIMEOUT", "Request timeout"));
        this.#socketOnError(socket, new NodeError("ERR_HTTP_REQUEST_TIMEOUT", "Request timeout"));
      }
    }
  }

  connectionListener(socket: Socket): void {
    const s = this.#settings;
    socket.server = this.#server;
    if (s.timeout) socket.setTimeout(s.timeout);
    socket.on("timeout", () => this.#socketOnTimeout(socket));
    const parser = allocParser(HTTPParserRequest, s.maxHeaderSize || 16384, !!s.insecureHTTPParser);
    parser.socket = socket;
    parser.joinDuplicateHeaders = !!s.joinDuplicateHeaders;
    socket.parser = parser;
    if (typeof s.maxHeadersCount === "number") parser.maxHeaderPairs = s.maxHeadersCount;
    const state: ConnectionState = {
      outgoing: [],
      incoming: [],
      outgoingData: 0,
      requestsCount: 0,
      keepAliveTimeoutSet: false,
      onData: (d) => this.#socketOnData(socket, parser, state, d),
      onEnd: () => this.#socketOnEnd(socket, parser, state),
      onClose: () => this.#socketOnClose(socket, state),
      onDrain: () => socketOnDrain(socket, state),
      onPendingData: (delta: number) => {
        state.outgoingData += delta;
        socketOnDrain(socket, state);
      },
      onResFinish: (msg: OutgoingMessage) => this.#resOnFinish(msg as ServerResponse, socket, state),
      headersStarted: 0,
      headersDone: false,
    };
    this.#connections.add(socket);
    this.#states.set(socket, state);
    socket.on("data", state.onData);
    socket.on("error", (e: Error) => this.#socketOnError(socket, e));
    socket.on("end", state.onEnd);
    socket.on("close", state.onClose);
    socket.on("drain", state.onDrain);
    parser.onIncoming = (req, keepAlive) => this.#parserOnIncoming(socket, state, req, keepAlive);
    socket._paused = false;
  }

  #socketOnData(socket: Socket, parser: HTTPParser, state: ConnectionState, d: Buffer): void {
    if (!state.headersStarted) {
      state.headersStarted = uv.now();
      state.headersDone = false;
    }
    const ret = parser.execute(d);
    this.#onParserExecuteCommon(socket, parser, state, ret, d);
  }

  #onParserExecuteCommon(socket: Socket, parser: HTTPParser, state: ConnectionState, ret: number | ParseError, d: Buffer): void {
    if (ret instanceof ParseError) {
      ret.rawPacket = d;
      this.#socketOnError(socket, ret);
      return;
    }
    const req = parser.incoming;
    if (req?.upgrade) {
      const eventName = req.method === "CONNECT" ? "connect" : "upgrade";
      socket.removeListener("data", state.onData);
      socket.removeListener("end", state.onEnd);
      socket.removeListener("close", state.onClose);
      socket.removeListener("drain", state.onDrain);
      socket.removeAllListeners("timeout");
      this.#states.delete(socket);
      this.#connections.delete(socket);
      parser.finish();
      freeParser(parser, null, socket);
      if (this.#server.listenerCount(eventName) > 0) {
        const bodyHead = d.subarray(ret, d.length);
        socket.readableFlowing = null;
        if (eventName === "connect") this.#server.emit("connect", req, socket, bodyHead);
        else this.#server.emit("upgrade", req, socket, bodyHead);
      } else {
        socket.destroy();
      }
    } else if (req && req.method === "PRI") {
      socket.destroy();
    }
  }

  #socketOnEnd(socket: Socket, parser: HTTPParser, state: ConnectionState): void {
    const ret = parser.finish();
    if (ret instanceof ParseError) {
      this.#socketOnError(socket, ret);
    } else if (!this.#settings.httpAllowHalfOpen) {
      socket.end();
    } else if (state.outgoing.length) {
      state.outgoing[state.outgoing.length - 1]!._last = true;
    } else if (socket._httpMessage) {
      socket._httpMessage._last = true;
    } else {
      socket.end();
    }
  }

  #socketOnClose(socket: Socket, state: ConnectionState): void {
    const activeRes = socket._httpMessage;
    this.#connections.delete(socket);
    this.#states.delete(socket);
    freeParser(socket.parser, null, socket);
    while (state.incoming.length) state.incoming.shift()!.destroy(connReset("aborted"));
    while (state.outgoing.length) state.outgoing.shift()!.destroy(connReset("aborted"));
    if (activeRes) activeRes._emitClose();
  }

  #socketOnError(socket: Socket, e: Error): void {
    if (socket.listenerCount("error") <= 1) socket.on("error", () => {});
    if (!this.#server.emit("clientError", e, socket)) {
      if (socket.writable && (!socket._httpMessage || !socket._httpMessage._headerSent)) {
        const code = (e as NodeJS.ErrnoException).code;
        const response = code === "HPE_HEADER_OVERFLOW" ? requestHeaderFieldsTooLargeResponse
          : code === "ERR_HTTP_REQUEST_TIMEOUT" ? requestTimeoutResponse
          : badRequestResponse;
        socket.write(response);
      }
      socket.destroy(e);
    }
  }

  #socketOnTimeout(socket: Socket): void {
    const req = socket.parser?.incoming;
    const reqTimeout = !!req && !req.complete && req.emit("timeout", socket);
    const res = socket._httpMessage;
    const resTimeout = !!res && res.emit("timeout", socket);
    const serverTimeout = this.#server.emit("timeout", socket);
    if (!reqTimeout && !resTimeout && !serverTimeout) socket.destroy();
  }

  #parserOnIncoming(socket: Socket, state: ConnectionState, req: IncomingMessage, keepAlive: boolean): number {
    const s = this.#settings;
    state.headersDone = true;
    if (state.keepAliveTimeoutSet) {
      socket._clearKeepAliveTimeout();
      if (s.timeout) socket.setTimeout(s.timeout);
      state.keepAliveTimeoutSet = false;
    }
    if (req.upgrade) {
      req.upgrade = req.method === "CONNECT" || !!s.shouldUpgradeCallback(req);
      if (req.upgrade) return 2;
    }
    state.incoming.push(req);
    if (!socket._paused) {
      if (socket.writableNeedDrain || state.outgoingData >= socket.writableHighWaterMark) {
        socket._paused = true;
        socket.pause();
      }
    }
    const res = new ServerResponse(req);
    res._setServerOptions(socket.writableHighWaterMark, s.rejectNonStandardBodyWrites);
    res._keepAliveTimeout = s.keepAliveTimeout;
    res._maxRequestsPerSocket = s.maxRequestsPerSocket;
    res._onPendingData = state.onPendingData;
    res.shouldKeepAlive = keepAlive;
    res._setUniqueHeaders(this.#uniqueHeaders);
    if (socket._httpMessage) state.outgoing.push(res);
    else res._assignServerSocket(socket);
    res._onServerFinish = state.onResFinish;
    let handled = false;
    if (req.httpVersionMajor === 1 && req.httpVersionMinor === 1) {
      if (s.requireHostHeader && !req._hasHeader("host")) {
        res.writeHead(400, ["Connection", "close"]);
        res.end();
        return 0;
      }
      const limited = typeof s.maxRequestsPerSocket === "number" && s.maxRequestsPerSocket > 0;
      if (limited) {
        state.requestsCount++;
        res.maxRequestsOnConnectionReached = s.maxRequestsPerSocket <= state.requestsCount;
      }
      if (limited && s.maxRequestsPerSocket < state.requestsCount) {
        handled = true;
        this.#server.emit("dropRequest", req, socket);
        res.writeHead(503);
        res.end();
      } else if (req._hasHeader("expect")) {
        handled = true;
        if (continueExpression.test(req.headers.expect ?? "")) {
          res._expect_continue = true;
          if (this.#server.listenerCount("checkContinue") > 0) {
            this.#server.emit("checkContinue", req, res);
          } else {
            res.writeContinue();
            this.#server.emit("request", req, res);
          }
        } else if (this.#server.listenerCount("checkExpectation") > 0) {
          this.#server.emit("checkExpectation", req, res);
        } else {
          res.writeHead(417);
          res.end();
        }
      }
    }
    if (!handled) this.#server.emit("request", req, res);
    return 0;
  }

  #resOnFinish(res: ServerResponse, socket: Socket, state: ConnectionState): void {
    const req = state.incoming.shift() ?? res.req;
    state.headersStarted = 0;
    if (!req._consuming && !req._readableState.resumeScheduled) req._dump();
    res._resetServerHooks();
    res.detachSocket(socket);
    clearIncoming(req);
    scheduleResClose(res);
    if (res._last) {
      socket.destroySoon();
    } else if (state.outgoing.length === 0) {
      const s = this.#settings;
      const keepAliveTimeout = Number.isFinite(s.keepAliveTimeout) && s.keepAliveTimeout >= 0 ? s.keepAliveTimeout : 0;
      const buffer = Number.isFinite(s.keepAliveTimeoutBuffer) && s.keepAliveTimeoutBuffer >= 0 ? s.keepAliveTimeoutBuffer : 1e3;
      if (keepAliveTimeout) {
        socket._setKeepAliveTimeout(keepAliveTimeout + buffer);
        state.keepAliveTimeoutSet = true;
      }
    } else {
      const m = state.outgoing.shift();
      if (m) m._assignServerSocket(socket);
    }
  }
}

export class Server extends net.Server {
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
    super({ allowHalfOpen: true, noDelay: o.noDelay ?? true, keepAlive: o.keepAlive, keepAliveInitialDelay: o.keepAliveInitialDelay, highWaterMark: o.highWaterMark });
    storeHTTPOptions(this, this, o);
    this.#http = new HttpServerCore(this, this, o);
    if (requestListener) this.on("request", requestListener);
    this.on("connection", (socket: Socket) => this.#http.connectionListener(socket));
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

function socketOnDrain(socket: Socket, state: ConnectionState): void {
  const needPause = state.outgoingData > socket.writableHighWaterMark;
  if (socket._paused && !needPause) {
    socket._paused = false;
    socket.resume();
  }
  const msg = socket._httpMessage;
  if (msg && !msg.finished && msg.writableNeedDrain && msg.writableLength === 0) msg.emit("drain");
}

const linkValueRegExp = /^(?:<[^>\r\n]*>)(?:\s*;\s*[^;"\s]+(?:=(")?[^;"\s]*\1)?)*$/;

function linkHeaderValue(hints: string | string[]): string {
  const reject = (v: unknown): never => {
    throw invalidArgValue("hints", v, 'must be an array or string of format "</styles.css>; rel=preload; as=style"');
  };
  if (typeof hints === "string") {
    if (!linkValueRegExp.test(hints)) reject(hints);
    return hints;
  }
  let result = "";
  for (let i = 0; i < hints.length; i++) {
    const link = hints[i]!;
    if (!linkValueRegExp.test(link)) reject(link);
    result += link;
    if (i !== hints.length - 1) result += ", ";
  }
  return result;
}

function informationHeader(name: string, value: string): string {
  validateHeaderName(name);
  validateHeaderValue(name, value);
  return `${name}: ${value}\r\n`;
}

function clearIncoming(req: IncomingMessage): void {
  const parser = req.socket?.parser;
  if (parser && parser.incoming === req) {
    if (req.readableEnded) {
      parser.incoming = null;
    } else if (req._dumped && !req._hasAnyListeners() && req._readableState.length === 0) {
      req._clearParserOnEnd = true;
    } else {
      req.once("end", () => clearIncoming(req));
    }
  }
}

const pendingClose: ServerResponse[] = [];
let pendingCloseHead = 0;
let closeScheduled = false;

function flushResClose(): void {
  closeScheduled = false;
  try {
    while (pendingCloseHead < pendingClose.length) {
      const res = pendingClose[pendingCloseHead++]!;
      if (pendingCloseHead === pendingClose.length) {
        pendingClose.length = 0;
        pendingCloseHead = 0;
      }
      res._emitClose();
    }
  } finally {
    if (pendingCloseHead < pendingClose.length && !closeScheduled) {
      closeScheduled = true;
      process.nextTick(flushResClose);
    }
  }
}

function scheduleResClose(res: ServerResponse): void {
  pendingClose.push(res);
  if (!closeScheduled) {
    closeScheduled = true;
    process.nextTick(flushResClose);
  }
}

function parseUniqueHeaders(headers: Array<string | string[]> | undefined): string[] | null {
  if (headers == null) return null;
  if (!Array.isArray(headers)) throw invalidArgType("options.uniqueHeaders", "Array", headers);
  const out: string[] = [];
  for (const h of headers) {
    if (Array.isArray(h)) for (const x of h) out.push(x.toLowerCase());
    else out.push(h.toLowerCase());
  }
  return out;
}

export function connReset(message: string): Error {
  const e = new Error(message) as NodeJS.ErrnoException;
  e.code = "ECONNRESET";
  return e;
}

export function createServer(requestListener?: RequestListener): Server;
export function createServer(options: ServerOptions, requestListener?: RequestListener): Server;
export function createServer(options?: ServerOptions | RequestListener, requestListener?: RequestListener): Server {
  if (typeof options === "function") return new Server(options);
  return new Server(options ?? {}, requestListener);
}
