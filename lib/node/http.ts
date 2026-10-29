// `node:http`, which is node's `http.js` over the modules beside it in
// `internal/http/`, each a port of the `_http_*.js` file of the same name.
// `serve` is this compiler's own, the handler-shaped server, and is the
// table's under `tsllvm:internal/http`.
import { methods, setMaxIdleHTTPParsers } from "./internal/http/common.ts";
import { Agent, globalAgent } from "./internal/http/agent.ts";
import { ClientRequest, get, request } from "./internal/http/client.ts";
import { IncomingMessage } from "./internal/http/incoming.ts";
import { OutgoingMessage, validateHeaderName, validateHeaderValue } from "./internal/http/outgoing.ts";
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
  request,
  setMaxIdleHTTPParsers,
  validateHeaderName,
  validateHeaderValue,
};

export { serve } from "tsllvm:internal/http";

export type { AgentOptions } from "./internal/http/agent.ts";
export type { ClientRequestArgs, InformationEvent, RequestOptions } from "./internal/http/client.ts";
export type { IncomingHttpHeaders, IncomingHttpStatusHeader } from "./internal/http/incoming.ts";
export type { OutgoingHttpHeader, OutgoingHttpHeaders } from "./internal/http/outgoing.ts";
export type { RequestListener, ServerOptions } from "./internal/http/server.ts";

export const METHODS: string[] = methods.slice();

// node's `--max-http-header-size`, which a program cannot change at run time.
export const maxHeaderSize = 16384;
