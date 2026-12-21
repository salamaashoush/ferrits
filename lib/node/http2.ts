// `node:http2`, which is node's `http2.js` over `internal/http2/`: sessions
// and streams over nghttp2, the servers that make a session per connection,
// and the request and response an HTTP/1 handler takes.
export { Http2ServerRequest, Http2ServerResponse } from "./internal/http2/compat.ts";
export { constants } from "./internal/http2/constants.ts";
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
