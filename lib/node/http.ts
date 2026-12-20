// `node:http`, which is node's `http.js` over the modules beside it in
// `internal/http/`, each a port of the `_http_*.js` file of the same name.
// `serve` is this compiler's own, the handler-shaped server, and is the
// table's under `ferrits:internal/http`.
import { methods, setMaxIdleHTTPParsers } from "./internal/http/common.ts";
import { Agent, globalAgent } from "./internal/http/agent.ts";
import { ClientRequest, get, request } from "./internal/http/client.ts";
import { IncomingMessage } from "./internal/http/incoming.ts";
import { OutgoingMessage, isValidHeaderName, isValidHeaderValue, validateHeaderName, validateHeaderValue } from "./internal/http/outgoing.ts";
import { inspect } from "node:util";
import { NodeTypeError, outOfRange } from "./internal/errors.ts";
import { STATUS_CODES, Server, ServerResponse, createServer } from "./internal/http/server.ts";

export {
  Agent,
  ClientRequest,
  IncomingMessage,
  OutgoingMessage,
  STATUS_CODES,
  Server,
  ServerResponse,
  createServer,
  get,
  globalAgent,
  isValidHeaderName,
  isValidHeaderValue,
  request,
  setMaxIdleHTTPParsers,
  validateHeaderName,
  validateHeaderValue,
};

export { serve } from "ferrits:internal/http";
// The Web classes node hangs on `http`, which are the globals.
export { CloseEvent, MessageEvent, WebSocket } from "ferrits:internal/http";

export type { AgentOptions } from "./internal/http/agent.ts";
export type { ClientRequestArgs, InformationEvent, RequestOptions } from "./internal/http/client.ts";
export type { IncomingHttpHeaders, IncomingHttpStatusHeader } from "./internal/http/incoming.ts";
export type { OutgoingHttpHeader, OutgoingHttpHeaders } from "./internal/http/outgoing.ts";
export type { RequestListener, ServerOptions } from "./internal/http/server.ts";

export const METHODS: string[] = methods.slice();

// node's `--max-http-header-size`, which a program cannot change at run time.
export const maxHeaderSize = 16384;

function maskBytes(key: ArrayBufferView): Uint8Array {
  if (key.byteLength !== 4) {
    throw new NodeTypeError("ERR_INVALID_ARG_VALUE", `The argument 'mask' must be 4 bytes long. Received ${inspect(key)}`);
  }
  return new Uint8Array(key.buffer, key.byteOffset, 4);
}

function checkInteger(value: number, name: string, min: number, max: number): void {
  if (!Number.isInteger(value)) throw outOfRange(name, "an integer", value);
  if (value < min || value > max) throw outOfRange(name, `>= ${min} && <= ${max}`, value);
}

// RFC 6455's masking, `length` bytes of `source` XORed with the four of `key`
// into `output` from `offset`. The two may be one buffer, so a source that
// the output would overwrite before it is read is copied first, as node's
// binding does.
export function websocketMask(source: ArrayBufferView, key: ArrayBufferView, output: ArrayBufferView, offset: number, length: number): void {
  const mask = maskBytes(key);
  checkInteger(offset, "offset", 0, output.byteLength);
  checkInteger(length, "length", 0, source.byteLength);
  if (length > output.byteLength - offset) throw outOfRange("length", `<= ${output.byteLength - offset}`, length);
  let from = new Uint8Array(source.buffer, source.byteOffset, length);
  const to = new Uint8Array(output.buffer, output.byteOffset + offset, length);
  if (source.buffer === output.buffer && to.byteOffset > from.byteOffset && to.byteOffset < from.byteOffset + length) {
    from = from.slice();
  }
  for (let i = 0; i < length; i++) to[i] = from[i]! ^ mask[i & 3]!;
}

export function websocketUnmask(buffer: ArrayBufferView, key: ArrayBufferView): void {
  const mask = maskBytes(key);
  const bytes = new Uint8Array(buffer.buffer, buffer.byteOffset, buffer.byteLength);
  for (let i = 0; i < bytes.length; i++) bytes[i] = bytes[i]! ^ mask[i & 3]!;
}

let activeProxyConfig: Record<string, string | undefined> | null = null;

export function setGlobalProxyFromEnv(proxyEnv?: Record<string, string | undefined>): () => void {
  const prev = activeProxyConfig;
  const source = proxyEnv ?? process.env;
  activeProxyConfig = {
    HTTP_PROXY: source["HTTP_PROXY"] ?? source["http_proxy"],
    HTTPS_PROXY: source["HTTPS_PROXY"] ?? source["https_proxy"],
    NO_PROXY: source["NO_PROXY"] ?? source["no_proxy"],
  };
  let restored = false;
  return () => {
    if (restored) return;
    restored = true;
    activeProxyConfig = prev;
  };
}
