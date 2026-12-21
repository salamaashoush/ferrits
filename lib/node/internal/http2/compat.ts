// node's `internal/http2/compat.js`: the request and response `http.Server`'s
// listeners take, over one HTTP/2 stream, which is what a server's `request`
// event hands a program written for HTTP/1.
import { Readable, Stream } from "../../stream.ts";
import type { Socket } from "../../net.ts";
import { NodeError, NodeTypeError, invalidArgType } from "../errors.ts";
import { checkIsHttpToken } from "../http/common.ts";
import type { IncomingHttpHeaders, OutgoingHttpHeaders, ServerHttp2Stream } from "./core.ts";

export class Http2ServerRequest extends Readable<Buffer> {
  #stream: ServerHttp2Stream;
  #headers: IncomingHttpHeaders;
  #rawHeaders: string[];
  #trailers: IncomingHttpHeaders = {};
  #rawTrailers: string[] = [];
  #aborted = false;
  #didRead = false;
  #url: string;
  #method: string;
  #abortController: AbortController | null = null;
  complete = false;

  constructor(stream: ServerHttp2Stream, headers: IncomingHttpHeaders, rawHeaders: string[]) {
    super({ autoDestroy: false });
    this.#stream = stream;
    this.#headers = headers;
    this.#rawHeaders = rawHeaders;
    this.#url = String(headers[":path"] ?? "");
    this.#method = String(headers[":method"] ?? "");
    stream.on("trailers", (trailers: IncomingHttpHeaders, _flags: number, raw: string[]) => {
      this.#trailers = trailers;
      this.#rawTrailers = raw;
    });
    stream.on("data", (chunk: Buffer) => {
      if (!this.push(chunk)) stream.pause();
    });
    stream.on("end", () => {
      this.complete = true;
      this.push(null);
    });
    stream.on("error", () => {});
    stream.on("close", () => {
      if (!this.complete) {
        this.#aborted = true;
        if (this.#abortController !== null && !this.#abortController.signal.aborted) {
          this.#abortController.abort();
        }
        this.emit("aborted");
      }
      this.emit("close");
    });
    stream.on("timeout", () => this.emit("timeout"));
  }

  get aborted(): boolean {
    return this.#aborted;
  }
  get signal(): AbortSignal {
    if (this.#abortController === null) {
      this.#abortController = new AbortController();
      if (this.#aborted) this.#abortController.abort();
    }
    return this.#abortController.signal;
  }
  get stream(): ServerHttp2Stream {
    return this.#stream;
  }
  get headers(): IncomingHttpHeaders {
    return this.#headers;
  }
  get rawHeaders(): string[] {
    return this.#rawHeaders;
  }
  get trailers(): IncomingHttpHeaders {
    return this.#trailers;
  }
  get rawTrailers(): string[] {
    return this.#rawTrailers;
  }
  get httpVersionMajor(): number {
    return 2;
  }
  get httpVersionMinor(): number {
    return 0;
  }
  get httpVersion(): string {
    return "2.0";
  }
  get socket(): Socket {
    return this.#stream.session.socket;
  }
  get connection(): Socket {
    return this.socket;
  }
  get method(): string {
    return this.#method;
  }
  set method(method: string) {
    if (typeof method !== "string" || method.trim() === "") throw invalidArgType("method", "string", method);
    this.#method = method;
  }
  get authority(): string {
    return String(this.#headers[":authority"] ?? this.#headers["host"] ?? "");
  }
  get scheme(): string {
    return String(this.#headers[":scheme"] ?? "");
  }
  get url(): string {
    return this.#url;
  }
  set url(url: string) {
    this.#url = url;
  }

  setTimeout(msecs: number, callback?: () => void): this {
    this.#stream.setTimeout(msecs, callback);
    return this;
  }

  override _read(_n: number): void {
    if (!this.#didRead) this.#didRead = true;
    this.#stream.resume();
  }
}

export class Http2ServerResponse extends Stream {
  #stream: ServerHttp2Stream;
  #request: Http2ServerRequest;
  #headers: Map<string, string | string[] | number> = new Map();
  #names: Map<string, string> = new Map();
  #trailers: OutgoingHttpHeaders = {};
  #ending = false;
  #finished = false;
  #closed = false;
  statusCode = 200;
  statusMessage = "";
  sendDate = true;

  constructor(stream: ServerHttp2Stream, request: Http2ServerRequest) {
    super();
    this.#stream = stream;
    this.#request = request;
    stream.on("wantTrailers", () => this.#stream.sendTrailers(this.#trailers));
    stream.on("finish", () => {
      this.#finished = true;
      this.emit("finish");
    });
    stream.on("close", () => {
      this.#closed = true;
      this.emit("close");
    });
    stream.on("timeout", () => this.emit("timeout"));
    stream.on("drain", () => this.emit("drain"));
  }

  get req(): Http2ServerRequest {
    return this.#request;
  }
  get stream(): ServerHttp2Stream {
    return this.#stream;
  }
  get socket(): Socket {
    return this.#stream.session.socket;
  }
  get connection(): Socket {
    return this.socket;
  }
  get headersSent(): boolean {
    return this.#stream.headersSent;
  }
  get finished(): boolean {
    return this.#ending;
  }
  get writableEnded(): boolean {
    return this.#ending;
  }
  get writableFinished(): boolean {
    return this.#finished;
  }
  get closed(): boolean {
    return this.#closed;
  }
  get writableCorked(): number {
    return this.#stream.writableCorked;
  }
  get writableHighWaterMark(): number {
    return this.#stream.writableHighWaterMark;
  }
  get writableLength(): number {
    return this.#stream.writableLength;
  }

  setHeader(name: string, value: string | string[] | number): this {
    if (this.headersSent) throw new NodeError("ERR_HTTP2_HEADERS_SENT", "Response has already been initiated.");
    if (!checkIsHttpToken(name)) throw new NodeTypeError("ERR_INVALID_HTTP_TOKEN", `Header name must be a valid HTTP token ["${name}"]`);
    const key = name.toLowerCase();
    this.#headers.set(key, value);
    this.#names.set(key, name);
    return this;
  }

  setHeaders(headers: Headers | Map<string, string | string[] | number>): this {
    if (this.headersSent) {
      throw new NodeError("ERR_HTTP2_HEADERS_SENT", "Response has already been initiated.");
    }
    if (!(headers instanceof Map) && !(headers instanceof Headers)) {
      throw invalidArgType("headers", ["Headers", "Map"], headers);
    }
    const cookies: string[] = [];
    if (headers instanceof Map) {
      for (const [key, value] of headers) {
        if (key.toLowerCase() === "set-cookie") {
          if (Array.isArray(value)) cookies.push(...value);
          else cookies.push(String(value));
          continue;
        }
        this.setHeader(key, value);
      }
    } else {
      for (const [key, value] of headers) {
        if (key.toLowerCase() === "set-cookie") {
          cookies.push(value);
          continue;
        }
        this.setHeader(key, value);
      }
    }
    if (cookies.length) {
      this.setHeader("set-cookie", cookies);
    }
    return this;
  }

  appendHeader(name: string, value: string | string[]): this {
    const key = name.toLowerCase();
    const had = this.#headers.get(key);
    if (had === undefined) return this.setHeader(name, value);
    const list = Array.isArray(had) ? had.slice() : [String(had)];
    if (Array.isArray(value)) list.push(...value);
    else list.push(value);
    this.#headers.set(key, list);
    return this;
  }

  getHeader(name: string): string | string[] | number | undefined {
    return this.#headers.get(name.toLowerCase());
  }

  getHeaderNames(): string[] {
    return [...this.#headers.keys()];
  }

  getHeaders(): OutgoingHttpHeaders {
    const out: OutgoingHttpHeaders = {};
    for (const [k, v] of this.#headers) out[k] = v;
    return out;
  }

  hasHeader(name: string): boolean {
    return this.#headers.has(name.toLowerCase());
  }

  removeHeader(name: string): void {
    if (this.headersSent) throw new NodeError("ERR_HTTP2_HEADERS_SENT", "Response has already been initiated.");
    this.#headers.delete(name.toLowerCase());
  }

  addTrailers(headers: OutgoingHttpHeaders): void {
    for (const k of Object.keys(headers)) this.#trailers[k] = headers[k];
  }

  setTimeout(msecs: number, callback?: () => void): this {
    this.#stream.setTimeout(msecs, callback);
    return this;
  }

  writeHead(statusCode: number, statusMessage?: string | OutgoingHttpHeaders, headers?: OutgoingHttpHeaders): this {
    if (this.headersSent) throw new NodeError("ERR_HTTP2_HEADERS_SENT", "Response has already been initiated.");
    const given = typeof statusMessage === "string" ? headers : statusMessage;
    this.statusCode = statusCode;
    if (given) for (const k of Object.keys(given)) {
      const v = given[k];
      if (v !== undefined) this.setHeader(k, v);
    }
    this.#begin();
    return this;
  }

  #begin(): void {
    if (this.headersSent) return;
    const headers: OutgoingHttpHeaders = { ":status": this.statusCode };
    for (const [k, v] of this.#headers) headers[k] = v;
    if (this.sendDate && !this.#headers.has("date")) headers["date"] = new Date().toUTCString();
    const waitForTrailers = Object.keys(this.#trailers).length > 0;
    this.#stream.respond(headers, { waitForTrailers, endStream: false });
  }

  write(chunk: string | Uint8Array, encoding?: BufferEncoding | ((err?: Error | null) => void), cb?: (err?: Error | null) => void): boolean {
    if (this.#ending) throw new NodeError("ERR_STREAM_WRITE_AFTER_END", "write after end");
    const done = typeof encoding === "function" ? encoding : cb;
    const enc = typeof encoding === "string" ? encoding : "utf8";
    this.#begin();
    const data = typeof chunk === "string" ? Buffer.from(chunk, enc) : Buffer.from(chunk);
    return this.#stream.write(data, done);
  }

  end(chunk?: string | Uint8Array | (() => void), encoding?: BufferEncoding | (() => void), cb?: () => void): this {
    let done = cb;
    let data: Buffer | null = null;
    if (typeof chunk === "function") done = chunk;
    else if (chunk !== undefined && chunk !== null) {
      const enc = typeof encoding === "string" ? encoding : "utf8";
      data = typeof chunk === "string" ? Buffer.from(chunk, enc) : Buffer.from(chunk);
    }
    if (typeof encoding === "function") done = encoding;
    if (this.#ending) {
      if (done) process.nextTick(done);
      return this;
    }
    if (data && !this.headersSent && !this.#headers.has("content-length")) this.#headers.set("content-length", data.length);
    this.#begin();
    this.#ending = true;
    if (done) this.once("finish", done);
    if (data) this.#stream.end(data);
    else this.#stream.end();
    return this;
  }

  writeContinue(): void {
    this.#stream.additionalHeaders({ ":status": 100 });
  }

  writeProcessing(callback?: () => void): void {
    this.writeInformation(102);
    if (callback) process.nextTick(callback);
  }

  writeEarlyHints(hints: Record<string, string | string[]>): void {
    const headers: OutgoingHttpHeaders = { ":status": 103 };
    for (const k of Object.keys(hints)) headers[k] = hints[k];
    this.#stream.additionalHeaders(headers);
  }

  writeInformation(statusCode: number, headers?: OutgoingHttpHeaders): void {
    const out: OutgoingHttpHeaders = { ":status": statusCode };
    if (headers) {
      for (const k of Object.keys(headers)) out[k] = headers[k];
    }
    this.#stream.additionalHeaders(out);
  }

  flushHeaders(): void {
    this.#begin();
  }

  cork(): void {
    this.#stream.cork();
  }

  uncork(): void {
    this.#stream.uncork();
  }

  setTrailer(name: string, value: string | number | string[]): void {
    this.#trailers[name.toLowerCase()] = value;
  }

  get writableObjectMode(): boolean {
    return false;
  }

  createPushResponse(
    headers: OutgoingHttpHeaders,
    callback: (err: Error | null, res: Http2ServerResponse) => void,
  ): void {
    this.#stream.pushStream(headers, (err, pushStream) => {
      if (err) {
        callback(err, undefined as unknown as Http2ServerResponse);
        return;
      }
      const req = new Http2ServerRequest(pushStream, headers as IncomingHttpHeaders, []);
      const res = new Http2ServerResponse(pushStream, req);
      callback(null, res);
    });
  }
}

// node's `onServerStream`: a stream a `request` listener is waiting for, as
// the pair it takes.
export function compatRequest(stream: ServerHttp2Stream, headers: IncomingHttpHeaders, rawHeaders: string[]): [Http2ServerRequest, Http2ServerResponse] {
  const request = new Http2ServerRequest(stream, headers, rawHeaders);
  const response = new Http2ServerResponse(stream, request);
  return [request, response];
}
