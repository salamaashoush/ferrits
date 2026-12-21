// `node:http2`, which is node's `http2.js` over `internal/http2/`: sessions
// and streams over nghttp2, the servers that make a session per connection,
// and the request and response an HTTP/1 handler takes.
import {
  Http2ServerRequest as InternalHttp2ServerRequest,
  Http2ServerResponse as InternalHttp2ServerResponse,
} from "./internal/http2/compat.ts";
import { constants as internalConstants } from "./internal/http2/constants.ts";
import { NodeError, invalidArgType } from "./internal/errors.ts";
import type { IncomingHttpHeaders, ServerHttp2Stream } from "./internal/http2/core.ts";

export {
  ClientHttp2Session,
  ClientHttp2Stream,
  Http2SecureServer,
  Http2Server,
  Http2Session,
  Http2Stream,
  ServerHttp2Session,
  ServerHttp2Stream,
  connect,
  createSecureServer,
  createServer,
  getDefaultSettings,
  getPackedSettings,
  getUnpackedSettings,
  performServerHandshake,
  sensitiveHeaders,
} from "./internal/http2/core.ts";

export const constants = {
  ...internalConstants,
  STREAM_OPTION_AUTO_EMPTY_TRAILERS: 4,
};

export class Http2ServerRequest extends InternalHttp2ServerRequest {
  #abortController: AbortController | null = null;

  constructor(stream: ServerHttp2Stream, headers: IncomingHttpHeaders, rawHeaders: string[]) {
    super(stream, headers, rawHeaders);
    this.on("aborted", () => {
      if (this.#abortController !== null) this.#abortController.abort();
    });
  }

  get signal(): AbortSignal {
    if (this.#abortController === null) {
      this.#abortController = new AbortController();
      if (this.aborted) this.#abortController.abort();
    }
    return this.#abortController.signal;
  }
}

export class Http2ServerResponse extends InternalHttp2ServerResponse {
  setHeaders(headers: Headers | Map<string, string | string[]>): this {
    if (this.headersSent) {
      throw new NodeError("ERR_HTTP2_HEADERS_SENT", "Response has already been initiated.");
    }
    if (
      !headers ||
      Array.isArray(headers) ||
      typeof (headers as any).keys !== "function" ||
      typeof (headers as any).get !== "function"
    ) {
      throw invalidArgType("headers", ["Headers", "Map"], headers);
    }
    let cookies: string[] | null = null;
    for (const entry of headers as Iterable<[string, string | string[]]>) {
      const key = entry[0];
      const value = entry[1];
      if (key.toLowerCase() === "set-cookie") {
        if (cookies === null) cookies = [];
        if (Array.isArray(value)) {
          for (let i = 0; i < value.length; i++) cookies.push(value[i]!);
        } else {
          cookies.push(value);
        }
        continue;
      }
      this.setHeader(key, value);
    }
    if (cookies !== null) {
      this.setHeader("set-cookie", cookies);
    }
    return this;
  }

  writeProcessing(callback?: () => void): void {
    this.writeInformation(102);
    if (callback) process.nextTick(callback);
  }
}

export type {
  ClientSessionOptions,
  ClientSessionRequestOptions,
  IncomingHttpHeaders,
  OutgoingHttpHeaders,
  SecureClientSessionOptions,
  SecureServerOptions,
  ServerOptions,
  ServerStreamResponseOptions,
  SessionOptions,
  SessionState,
  Settings,
  StreamState,
} from "./internal/http2/core.ts";
