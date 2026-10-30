// node's `_http_agent.js`: the pool a client's requests share connections
// through, one list of sockets in use and one of free ones per origin.
import * as net from "../../net.ts";
import type { Socket, NetConnectOpts } from "../../net.ts";
import { EventEmitter } from "../../events.ts";
import { invalidArgType, invalidArgValue } from "../errors.ts";
import type { ClientRequest, RequestOptions } from "./client.ts";

export interface AgentOptions {
  keepAlive?: boolean | undefined;
  keepAliveMsecs?: number | undefined;
  maxSockets?: number | undefined;
  maxTotalSockets?: number | undefined;
  maxFreeSockets?: number | undefined;
  timeout?: number | undefined;
  scheduling?: "fifo" | "lifo" | undefined;
  defaultPort?: number | undefined;
  protocol?: string | undefined;
}

interface AgentEventMap {
  free: [socket: Socket, options: RequestOptions];
}


export class Agent extends EventEmitter<AgentEventMap> {
  defaultPort = 80;
  protocol = "http:";
  options: AgentOptions;
  requests: NodeJS.Dict<ClientRequest[]> = {};
  sockets: NodeJS.Dict<Socket[]> = {};
  freeSockets: NodeJS.Dict<Socket[]> = {};
  keepAliveMsecs: number;
  keepAlive: boolean;
  maxSockets: number;
  maxFreeSockets: number;
  maxTotalSockets: number;
  totalSocketCount = 0;
  scheduling: "fifo" | "lifo";
  // What a free socket's error does, one per socket so a reuse can take it
  // off again.
  #freeErrors: Map<Socket, (err: Error) => void> = new Map();

  static defaultMaxSockets: number = Infinity;

  constructor(options?: AgentOptions) {
    super();
    this.options = { ...options };
    if (options?.defaultPort) this.defaultPort = options.defaultPort;
    if (options?.protocol) this.protocol = options.protocol;
    this.keepAliveMsecs = options?.keepAliveMsecs || 1000;
    this.keepAlive = options?.keepAlive || false;
    this.maxSockets = options?.maxSockets || Agent.defaultMaxSockets;
    this.maxFreeSockets = options?.maxFreeSockets || 256;
    this.scheduling = options?.scheduling || "lifo";
    if (this.scheduling !== "fifo" && this.scheduling !== "lifo") {
      throw invalidArgValue("scheduling", this.scheduling, "must be one of: 'fifo', 'lifo'");
    }
    const total = options?.maxTotalSockets;
    if (total !== undefined) {
      if (typeof total !== "number") throw invalidArgType("maxTotalSockets", "number", total);
      if (total <= 0 || Number.isNaN(total)) {
        throw new RangeError(`The value of "maxTotalSockets" is out of range. It must be > 0. Received ${total}`);
      }
      this.maxTotalSockets = total;
    } else {
      this.maxTotalSockets = Infinity;
    }
    this.on("free", (socket, opts) => this.#onFree(socket, opts));
  }

  #onFree(socket: Socket, options: RequestOptions): void {
    const name = this.getName(options);
    if (!socket.writable) {
      socket.destroy();
      return;
    }
    const requests = this.requests[name];
    if (requests?.length) {
      const req = requests.shift()!;
      this.#setRequestSocket(req, socket);
      if (requests.length === 0) delete this.requests[name];
      return;
    }
    const req = socket._httpMessage as ClientRequest | null;
    if (!req || !req.shouldKeepAlive || !this.keepAlive) {
      socket.destroy();
      return;
    }
    const freeSockets = this.freeSockets[name] ?? [];
    const freeLen = freeSockets.length;
    let count = freeLen;
    const used = this.sockets[name];
    if (used) count += used.length;
    if (this.totalSocketCount > this.maxTotalSockets || count > this.maxSockets || freeLen >= this.maxFreeSockets || !this.keepSocketAlive(socket)) {
      socket.destroy();
      return;
    }
    this.freeSockets[name] = freeSockets;
    socket._httpMessage = null;
    this.removeSocket(socket, options);
    const onError = (): void => {
      this.#freeErrors.delete(socket);
      socket.destroy();
      socket.emit("agentRemove");
    };
    this.#freeErrors.set(socket, onError);
    socket.once("error", onError);
    freeSockets.push(socket);
  }

  createConnection(options: RequestOptions, _callback?: (err: Error | null, socket?: Socket) => void): Socket {
    return net.createConnection(connectOptions(options));
  }

  // node's `new defaultAgent.constructor()`, which is what `agent: false`
  // asks for: a pool of the default's kind holding nothing.
  _another(): Agent {
    return new Agent();
  }

  getName(options: RequestOptions = {}): string {
    let name = options.host || "localhost";
    name += ":";
    if (options.port) name += options.port;
    name += ":";
    if (options.localAddress) name += options.localAddress;
    if (options.family === 4 || options.family === 6) name += `:${options.family}`;
    if (options.socketPath) name += `:${options.socketPath}`;
    return name;
  }

  addRequest(req: ClientRequest, options: RequestOptions): void {
    const opts = this._withOptions(options);
    if (opts.socketPath) opts.path = opts.socketPath;
    normalizeServerName(opts, req);
    const name = this.getName(opts);
    this.sockets[name] ??= [];
    const freeSockets = this.freeSockets[name];
    let socket: Socket | undefined;
    if (freeSockets) {
      while (freeSockets.length && freeSockets[0]!.destroyed) freeSockets.shift();
      socket = this.scheduling === "fifo" ? freeSockets.shift() : freeSockets.pop();
      if (!freeSockets.length) delete this.freeSockets[name];
    }
    const freeLen = freeSockets ? freeSockets.length : 0;
    const sockLen = freeLen + this.sockets[name]!.length;
    if (socket) {
      this.reuseSocket(socket, req);
      this.#setRequestSocket(req, socket);
      this.sockets[name]!.push(socket);
    } else if (sockLen < this.maxSockets && this.totalSocketCount < this.maxTotalSockets) {
      this.createSocket(req, opts, (err, s) => {
        if (err || !s) process.nextTick(() => req.onSocket(null, err ?? undefined));
        else this.#setRequestSocket(req, s);
      });
    } else {
      (this.requests[name] ??= []).push(req);
    }
  }

  createSocket(req: ClientRequest, options: RequestOptions, cb: (err: Error | null, socket?: Socket) => void): void {
    const opts = this._withOptions(options);
    if (opts.socketPath) opts.path = opts.socketPath;
    normalizeServerName(opts, req);
    const name = this.getName(opts);
    opts._agentKey = name;
    opts.encoding = null;
    let called = false;
    const oncreate = (err: Error | null, s?: Socket): void => {
      if (called) return;
      called = true;
      if (err || !s) {
        cb(err);
        return;
      }
      (this.sockets[name] ??= []).push(s);
      this.totalSocketCount++;
      this.#installListeners(s, opts);
      cb(null, s);
    };
    const newSocket = req.createConnectionFn
      ? req.createConnectionFn(opts, oncreate)
      : this.createConnection(opts, oncreate);
    if (newSocket) oncreate(null, newSocket);
  }

  #installListeners(s: Socket, options: RequestOptions): void {
    const onFree = (): void => {
      this.emit("free", s, options);
    };
    s.on("free", onFree);
    const onClose = (): void => {
      this.totalSocketCount--;
      this.removeSocket(s, options);
    };
    s.on("close", onClose);
    const onTimeout = (): void => {
      const sockets = this.freeSockets;
      for (const name of Object.keys(sockets)) {
        if (sockets[name]!.includes(s)) {
          s.destroy();
          return;
        }
      }
    };
    s.on("timeout", onTimeout);
    const onRemove = (): void => {
      this.totalSocketCount--;
      this.removeSocket(s, options);
      s.removeListener("close", onClose);
      s.removeListener("free", onFree);
      s.removeListener("timeout", onTimeout);
      s.removeListener("agentRemove", onRemove);
    };
    s.on("agentRemove", onRemove);
  }

  removeSocket(s: Socket, options: RequestOptions): void {
    const name = this.getName(options);
    for (const sets of [this.sockets, this.freeSockets]) {
      const list = sets[name];
      if (list) {
        const index = list.indexOf(s);
        if (index !== -1) {
          list.splice(index, 1);
          if (list.length === 0) delete sets[name];
        }
      }
    }
    const requests = this.requests[name];
    if (requests?.length) {
      const req = requests[0]!;
      const used = this.sockets[name]?.length ?? 0;
      if (used < this.maxSockets && this.totalSocketCount < this.maxTotalSockets) {
        this.createSocket(req, options, (err, socket) => {
          if (err || !socket) req.onSocket(null, err ?? undefined);
          else socket.emit("free");
        });
      }
    }
  }

  keepSocketAlive(socket: Socket): boolean {
    socket.setKeepAlive(true, this.keepAliveMsecs);
    socket.unref();
    let agentTimeout = this.options.timeout || 0;
    const req = socket._httpMessage as ClientRequest | null;
    const hint = req?.res?.headers["keep-alive"];
    if (typeof hint === "string") {
      const m = /^timeout=(\d+)/.exec(hint);
      if (m) {
        const serverHint = Number.parseInt(m[1]!, 10) * 1000;
        if (serverHint > 1000) {
          const reduced = serverHint - 1000;
          if (agentTimeout === 0 || reduced < agentTimeout) agentTimeout = reduced;
        }
      }
    }
    if (socket.timeout !== agentTimeout) socket.setTimeout(agentTimeout);
    return true;
  }

  reuseSocket(socket: Socket, req: ClientRequest): void {
    req.reusedSocket = true;
    const onError = this.#freeErrors.get(socket);
    if (onError) {
      socket.removeListener("error", onError);
      this.#freeErrors.delete(socket);
    }
    socket.ref();
  }

  destroy(): void {
    for (const sets of [this.freeSockets, this.sockets]) {
      for (const name of Object.keys(sets)) {
        for (const s of sets[name]!) s.destroy();
      }
    }
  }

  // node's `{ __proto__: null, ...options, ...this.options }`: the agent's
  // own options win.
  _withOptions(options: RequestOptions): RequestOptions {
    const o: RequestOptions = { ...options };
    const a = this.options;
    if (a.timeout !== undefined) o.timeout = a.timeout;
    if (a.keepAlive !== undefined) o.keepAlive = a.keepAlive;
    if (a.defaultPort !== undefined) o.defaultPort = a.defaultPort;
    if (a.protocol !== undefined) o.protocol = a.protocol;
    return o;
  }

  #setRequestSocket(req: ClientRequest, socket: Socket): void {
    req.onSocket(socket);
    const agentTimeout = this.options.timeout || 0;
    if (req.timeout === undefined || req.timeout === agentTimeout) return;
    socket.setTimeout(req.timeout);
  }
}

// What `net.createConnection` is handed for a request: node passes the
// request's options whole, and these are the ones a socket reads.
export function connectOptions(o: RequestOptions): NetConnectOpts {
  const c: NetConnectOpts = {
    port: o.port == null ? undefined : Number(o.port),
    host: o.host ?? undefined,
    localAddress: o.localAddress,
    localPort: o.localPort,
    family: o.family,
    hints: o.hints,
    lookup: o.lookup,
    timeout: o.timeout,
    noDelay: o.noDelay,
    keepAlive: o.keepAlive,
    keepAliveInitialDelay: o.keepAliveInitialDelay,
  };
  if (o.socketPath) c.path = o.socketPath;
  return c;
}

function normalizeServerName(options: RequestOptions, req: ClientRequest): void {
  if (!options.servername && options.servername !== "") options.servername = calculateServerName(options, req);
}

// The name TLS asks for: the `Host` field without its port or brackets, and
// nothing where that is an address, which SNI may not carry.
function calculateServerName(options: RequestOptions, req: ClientRequest): string {
  let servername = options.host ?? "";
  const hostHeader = req.getHeader("host");
  if (hostHeader) {
    if (typeof hostHeader !== "string") throw invalidArgType("options.headers.host", "string", hostHeader);
    if (hostHeader.startsWith("[")) {
      const index = hostHeader.indexOf("]");
      servername = index === -1 ? hostHeader : hostHeader.substring(1, index);
    } else {
      servername = hostHeader.split(":", 1)[0]!;
    }
  }
  if (net.isIP(servername)) servername = "";
  return servername;
}

export const globalAgent: Agent = new Agent({ keepAlive: true, scheduling: "lifo", timeout: 5000 });
