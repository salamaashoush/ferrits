// `node:net`: node's `lib/net.js` and `internal/stream_base_commons.js` over
// `ferrits:internal/tcp_wrap` and `pipe_wrap`, as node's are over
// `internalBinding("tcp_wrap")` and `internalBinding("pipe_wrap")`.
//
// A `Socket` is a `Duplex` over a stream handle. The handle calls back into
// three functions given to it once: a read pushes what arrived and stops the
// handle where the push says the buffer is full, a write is tried on the spot
// and finishes there where the kernel takes all of it, and a connect reports
// on a later turn. A `Server` is an emitter over a listening handle that
// hands each connection it accepts to `onconnection` as a handle of its own.
//
// A child's piped descriptors are these sockets too, over handles opened on
// the descriptor, as node's are `net.Socket`s over `Pipe`s.

import * as uv from "ferrits:internal/uv";
import * as pipe from "ferrits:internal/pipe_wrap";
import * as tcp from "ferrits:internal/tcp_wrap";
import { canonical, isIP, isIPv4, isIPv6 } from "ferrits:internal/net";
import * as netPromisesBinding from "ferrits:internal/net/promises";
import * as dns from "node:dns";
import { EventEmitter } from "./events.ts";
import { Duplex, _finishPushReadBuffer, _pushReadBuffer, getDefaultHighWaterMark } from "./stream.ts";
import type { WriteChunk } from "./stream.ts";
import type { HTTPParser } from "./internal/http/common.ts";
import type { OutgoingMessage } from "./internal/http/outgoing.ts";
import type { IncomingMessage } from "./internal/http/incoming.ts";
import type { ServerResponse } from "./internal/http/server.ts";
import type { TLSSocket } from "./tls.ts";
import { NodeError, NodeRangeError, NodeTypeError, invalidArgType, invalidArgValue, outOfRange } from "./internal/errors.ts";

export { isIP, isIPv4, isIPv6 };

export type StreamHandle = ReturnType<typeof pipe.open>;

type Callback = (err?: Error | null) => void;

const noop = (): void => {};
const emptyWriteChunks: WriteChunk<Buffer>[] = [];

// libuv's codes the library tests for by number.
const UV_EOF = -4095;
const UV_EBADF = -9;
const UV_ENOTCONN = -107;
const UV_EADDRINUSE = -98;
const UV_ETIMEDOUT = -110;
const UV_ECANCELED = -125;

const UV_TCP_IPV6ONLY = 1;
const UV_TCP_REUSEPORT = 2;

const DEFAULT_IPV4_ADDR = "0.0.0.0";
const DEFAULT_IPV6_ADDR = "::";

export interface AddressInfo {
  address: string;
  family: string;
  port: number;
}

export type SocketReadyState = "opening" | "open" | "readOnly" | "writeOnly" | "closed";

export interface LookupOptions {
  family?: number | undefined;
  hints?: number | undefined;
  all?: boolean | undefined;
}

export type LookupFunction = (
  hostname: string,
  options: LookupOptions,
  callback: (err: Error | null, address: string | dns.LookupAddress[], family?: number) => void,
) => void;

export interface SocketConstructorOpts {
  fd?: number | undefined;
  allowHalfOpen?: boolean | undefined;
  readable?: boolean | undefined;
  writable?: boolean | undefined;
  signal?: AbortSignal | undefined;
  noDelay?: boolean | undefined;
  keepAlive?: boolean | undefined;
  keepAliveInitialDelay?: number | undefined;
  typeOfService?: number | undefined;
  highWaterMark?: number | undefined;
  readableHighWaterMark?: number | undefined;
  writableHighWaterMark?: number | undefined;
}

// What `connect` and `createConnection` read, TCP's fields and a pipe's
// `path` in one record: node's `NetConnectOpts` is the union of the two, and
// what a call wrote decides which it is, as `normalizeArgs` does.
export interface NetConnectOpts extends SocketConstructorOpts {
  port?: number | string | undefined;
  host?: string | undefined;
  path?: string | undefined;
  localAddress?: string | undefined;
  localPort?: number | undefined;
  hints?: number | undefined;
  family?: number | string | undefined;
  lookup?: LookupFunction | undefined;
  autoSelectFamily?: boolean | undefined;
  autoSelectFamilyAttemptTimeout?: number | undefined;
  timeout?: number | undefined;
}

export type TcpSocketConnectOpts = NetConnectOpts;
export type IpcSocketConnectOpts = NetConnectOpts;
export type SocketConnectOpts = NetConnectOpts;
export type TcpNetConnectOpts = NetConnectOpts;
export type IpcNetConnectOpts = NetConnectOpts;

export interface ListenOptions {
  port?: number | string | undefined;
  host?: string | undefined;
  path?: string | undefined;
  backlog?: number | undefined;
  exclusive?: boolean | undefined;
  ipv6Only?: boolean | undefined;
  reusePort?: boolean | undefined;
  readableAll?: boolean | undefined;
  writableAll?: boolean | undefined;
  fd?: number | undefined;
  signal?: AbortSignal | undefined;
}

export interface ServerOpts {
  allowHalfOpen?: boolean | undefined;
  pauseOnConnect?: boolean | undefined;
  noDelay?: boolean | undefined;
  keepAlive?: boolean | undefined;
  keepAliveInitialDelay?: number | undefined;
  highWaterMark?: number | undefined;
}

export interface SetKeepAliveOptions {
  enable?: boolean | undefined;
  initialDelay?: number | undefined;
  interval?: number | undefined;
  count?: number | undefined;
}

export interface DropArgument {
  localAddress?: string;
  localPort?: number;
  localFamily?: string;
  remoteAddress?: string;
  remotePort?: number;
  remoteFamily?: string;
}

let autoSelectFamilyDefault = true;
let autoSelectFamilyAttemptTimeoutDefault = 250;

export function getDefaultAutoSelectFamily(): boolean {
  return autoSelectFamilyDefault;
}

export function setDefaultAutoSelectFamily(value: boolean): void {
  if (typeof value !== "boolean") throw invalidArgType("value", "boolean", value);
  autoSelectFamilyDefault = value;
}

export function getDefaultAutoSelectFamilyAttemptTimeout(): number {
  return autoSelectFamilyAttemptTimeoutDefault;
}

export function setDefaultAutoSelectFamilyAttemptTimeout(value: number): void {
  validateInt32(value, "value", 1);
  autoSelectFamilyAttemptTimeoutDefault = value < 10 ? 10 : value;
}

function validateInt32(value: unknown, name: string, min: number = -2147483648, max: number = 2147483647): void {
  if (typeof value !== "number") throw invalidArgType(name, "number", value);
  if (!Number.isInteger(value)) throw outOfRange(name, "an integer", value);
  if (value < min || value > max) throw outOfRange(name, `>= ${min} && <= ${max}`, value);
}

// `validatePort`: a number or a numeric string in [0, 65536).
function validatePort(port: number | string, name: string = "Port"): number {
  let n = -1;
  if (typeof port === "number") n = port;
  else if (port.trim() !== "") n = Number(port);
  if (!Number.isInteger(n) || n < 0 || n > 0xffff) {
    const shown = typeof port === "string" ? `type string ('${port}')` : `type number (${port})`;
    throw new NodeRangeError("ERR_SOCKET_BAD_PORT", `${name} should be >= 0 and < 65536. Received ${shown}.`);
  }
  return n;
}

function toNumber(x: unknown): number | false {
  const n = Number(x);
  return n >= 0 ? n : false;
}

function isPipeName(s: unknown): s is string {
  return typeof s === "string" && toNumber(s) === false;
}

export type IPVersion = "ipv4" | "ipv6";

export interface SocketAddressInitOptions {
  address?: string | undefined;
  family?: IPVersion | undefined;
  flowlabel?: number | undefined;
  port?: number | undefined;
}

// node's `internal/socketaddress.js`: an address as the platform parsed it and
// writes it back, so `::0:1` and `::1` are one address. The four are fields
// rather than node's getters over a handle, which is what makes `inspect`
// print node's `SocketAddress { address: ... }` with no hook of its own.
export class SocketAddress {
  readonly address: string;
  readonly port: number;
  readonly family: IPVersion;
  readonly flowlabel: number;

  static isSocketAddress(value: unknown): value is SocketAddress {
    return value instanceof SocketAddress;
  }

  static parse(input: string): SocketAddress | undefined {
    if (typeof input !== "string") throw invalidArgType("input", "string", input);
    const url = URL.parse(`http://${input}`);
    if (url === null) return undefined;
    const host = url.hostname;
    const port = Number(url.port) | 0;
    try {
      if (host.startsWith("[") && host.endsWith("]")) return new SocketAddress({ address: host.slice(1, -1), port, family: "ipv6" });
      return new SocketAddress({ address: host, port });
    } catch {
      return undefined;
    }
  }

  constructor(options: SocketAddressInitOptions = {}) {
    if (options === null || typeof options !== "object") throw invalidArgType("options", "object", options);
    const family = String(options.family ?? "ipv4").toLowerCase();
    if (family !== "ipv4" && family !== "ipv6") throw invalidArgValue("options.family", options.family);
    const address = options.address ?? (family === "ipv4" ? "127.0.0.1" : "::");
    const port = options.port ?? 0;
    const flowlabel = options.flowlabel ?? 0;
    if (typeof address !== "string") throw invalidArgType("options.address", "string", address);
    validatePort(port, "options.port");
    validateInt32(flowlabel, "options.flowlabel", 0, 4294967295);
    const text = canonical(address, family === "ipv6" ? 6 : 4);
    if (text === "") throw new NodeError("ERR_INVALID_ADDRESS", "Invalid socket address");
    this.address = text;
    this.port = port | 0;
    this.family = family;
    this.flowlabel = family === "ipv6" ? flowlabel | 0 : 0;
  }

  toJSON(): { address: string; port: number; family: IPVersion; flowlabel: number } {
    return { address: this.address, port: this.port, family: this.family, flowlabel: this.flowlabel };
  }
}

function familyName(family: number): string {
  return family === 6 ? "IPv6" : "IPv4";
}

function socketToDnsFamily(family: number | string | undefined): number {
  if (family === "IPv4") return 4;
  if (family === "IPv6") return 6;
  return typeof family === "number" ? family : 0;
}

// `normalizeArgs`: the options and the callback out of node's three call
// shapes, `(options[, cb])`, `(path[, cb])` and `([port][, host][, cb])`.
function normalizeConnect(
  arg0: number | string | NetConnectOpts | undefined,
  arg1: string | (() => void) | undefined,
  arg2: (() => void) | undefined,
): [NetConnectOpts, (() => void) | null] {
  let options: NetConnectOpts = {};
  if (typeof arg0 === "object" && arg0 !== null) options = arg0;
  else if (isPipeName(arg0)) options = { path: arg0 };
  else if (arg0 !== undefined) {
    options = { port: arg0 };
    if (typeof arg1 === "string") options.host = arg1;
  }
  const cb = typeof arg2 === "function" ? arg2 : typeof arg1 === "function" ? arg1 : null;
  return [options, cb];
}

export class Socket extends Duplex<string | Buffer, Buffer> {
  connecting = false;
  _hadError = false;
  _host: string | null = null;
  _parent: Socket | null = null;
  server: Server | null = null;
  _server: Server | null = null;
  // What `node:http` hangs on a connection: its parser, and the response or
  // request being written to it.
  parser: HTTPParser | null = null;
  _httpMessage: OutgoingMessage | null = null;
  // An HTTP server's hold on a connection whose answers are backed up.
  _paused = false;
  timeout: number | undefined = undefined;
  autoSelectFamilyAttemptedAddresses: string[] = [];
  // node's is `kHandle` behind a `_handle` accessor, so it is neither printed
  // nor written as JSON with the socket.
  #handle: StreamHandle | null = null;
  #reading = false;
  // The write the handle is finishing, which is one at a time: `Writable`
  // holds the rest until this one's callback runs.
  #writing: Callback | null = null;
  #lastWriteQueueSize = 0;
  #peerEnded = false;
  #timer: NodeJS.Timeout | null = null;
  #timerDelay = 0;
  #timerActive = false;
  #timerAt = 0;
  #sockname: AddressInfo | null = null;
  #peername: AddressInfo | null = null;
  #setNoDelay: boolean;
  #setKeepAlive: boolean;
  #keepAliveDelay: number;
  #setTOS: number | undefined = undefined;
  #bytesRead = 0;
  #bytesWritten = 0;
  _pendingData: string | Buffer | WriteChunk<Buffer>[] | null = null;
  _pendingEncoding = "";
  _closeAfterHandlingError = false;
  #aborted = false;

  // node's `options.handle` and `pauseOnCreate`, which only this library
  // passes: a server's connection and a child's pipe are sockets over a
  // handle that already exists.
  constructor(options?: SocketConstructorOpts | number, handle?: StreamHandle, pauseOnCreate?: boolean) {
    const o: SocketConstructorOpts = typeof options === "number" ? { fd: options } : options ?? {};
    let delay = 0;
    if (o.keepAliveInitialDelay !== undefined) {
      if (typeof o.keepAliveInitialDelay !== "number") throw invalidArgType("options.keepAliveInitialDelay", "number", o.keepAliveInitialDelay);
      delay = o.keepAliveInitialDelay < 0 ? 0 : o.keepAliveInitialDelay;
    }
    super({
      allowHalfOpen: o.allowHalfOpen === true,
      emitClose: false,
      autoDestroy: true,
      decodeStrings: false,
      readable: o.readable,
      writable: o.writable,
      highWaterMark: o.highWaterMark,
      readableHighWaterMark: o.readableHighWaterMark,
      writableHighWaterMark: o.writableHighWaterMark,
      signal: o.signal,
    });
    this.#setNoDelay = o.noDelay === true;
    this.#setKeepAlive = o.keepAlive === true;
    this.#keepAliveDelay = ~~(delay / 1000);
    if (o.typeOfService !== undefined) validateInt32(o.typeOfService, "options.typeOfService", 0, 255);
    this.#setTOS = o.typeOfService;
    if (handle) {
      this.#handle = handle;
    } else if (o.fd !== undefined) {
      validateInt32(o.fd, "fd", 0);
      this.#handle = pipe.open(o.fd);
    }
    this.on("end", () => {
      if (!this.allowHalfOpen) this.#peerEnded = true;
    });
    this.#initHandle();
    if (this.#handle && o.readable !== false) {
      if (pauseOnCreate) {
        this.#reading = false;
        this.#handle.readStop();
        this.readableFlowing = false;
      } else {
        this.read(0);
      }
    }
    if (o.signal) this.#abortOn(o.signal);
  }

  get _handle(): StreamHandle | null {
    return this.#handle;
  }

  // What `new TLSSocket(socket)` takes over: the handle goes to the TLS
  // socket, which reads and writes it from then on, and this one is left with
  // nothing to close.
  _takeHandle(): StreamHandle | null {
    const handle = this.#handle;
    this.#handle = null;
    this.#reading = false;
    return handle;
  }

  // `initSocketHandle`: the handle's callbacks, registered once.
  #initHandle(): void {
    this._undestroy();
    this.#sockname = null;
    const handle = this.#handle;
    if (!handle) return;
    handle.onRead((nread, buffer) => this.#onRead(nread, buffer));
    handle.onWrite((status) => this.#onWrite(status));
  }

  // `addClientAbortSignalOption`: `Duplex` destroys the socket when the
  // signal aborts, and this is what stops an `autoSelectFamily` race from
  // trying the next address after it has.
  #abortOn(signal: AbortSignal): void {
    const onAbort = (): void => {
      this.#aborted = true;
    };
    if (signal.aborted) process.nextTick(onAbort);
    else process.nextTick(() => signal.addEventListener("abort", onAbort, { once: true }));
  }

  get bytesRead(): number {
    return this.#handle ? this.#handle.bytesRead : this.#bytesRead;
  }

  get _bytesDispatched(): number {
    return this.#handle ? this.#handle.bytesWritten : this.#bytesWritten;
  }

  get bytesWritten(): number {
    let bytes = this._bytesDispatched;
    for (const el of this.writableBuffer) {
      bytes += typeof el.chunk === "string" ? Buffer.byteLength(el.chunk, el.encoding as BufferEncoding) : el.chunk.length;
    }
    const data = this._pendingData;
    if (Array.isArray(data)) {
      for (const c of data) bytes += typeof c.chunk === "string" ? Buffer.byteLength(c.chunk, c.encoding as BufferEncoding) : c.chunk.length;
    } else if (typeof data === "string") {
      bytes += Buffer.byteLength(data, this._pendingEncoding as BufferEncoding);
    } else if (data) {
      bytes += data.length;
    }
    return bytes;
  }

  get bufferSize(): number {
    return this.writableLength;
  }

  get pending(): boolean {
    return !this.#handle || this.connecting;
  }

  get _connecting(): boolean {
    return this.connecting;
  }

  get readyState(): SocketReadyState {
    if (this.connecting) return "opening";
    if (this.readable && this.writable) return "open";
    if (this.readable && !this.writable) return "readOnly";
    if (!this.readable && this.writable) return "writeOnly";
    return "closed";
  }

  #getpeername(): AddressInfo | null {
    const handle = this.#handle;
    if (!handle || this.connecting) return this.#peername;
    if (!this.#peername) {
      if (handle.getpeername() !== 0) return null;
      this.#peername = { address: handle.peerAddress, family: familyName(handle.peerFamily), port: handle.peerPort };
    }
    return this.#peername;
  }

  #getsockname(): AddressInfo | null {
    const handle = this.#handle;
    if (!handle) return null;
    if (!this.#sockname) {
      if (handle.getsockname() !== 0) return null;
      this.#sockname = { address: handle.sockAddress, family: familyName(handle.sockFamily), port: handle.sockPort };
    }
    return this.#sockname;
  }

  get remoteAddress(): string | undefined {
    return this.#getpeername()?.address;
  }

  get remoteFamily(): string | undefined {
    return this.#getpeername()?.family;
  }

  get remotePort(): number | undefined {
    return this.#getpeername()?.port;
  }

  get localAddress(): string | undefined {
    return this.#getsockname()?.address;
  }

  get localPort(): number | undefined {
    return this.#getsockname()?.port;
  }

  get localFamily(): string | undefined {
    return this.#getsockname()?.family;
  }

  address(): AddressInfo | {} {
    return this.#getsockname() ?? {};
  }

  // `_unrefTimer`: every read and write puts the idle clock back to zero.
  _unrefTimer(): void {
    if (!this.#timerActive && this._parent === null) return;
    for (let s: Socket | null = this; s !== null; s = s._parent) {
      if (s.#timer && s.#timerActive) {
        if (s.#timerDelay >= 1000) {
          const now = uv.now();
          if (now - s.#timerAt < 250) continue;
          s.#timerAt = now;
        }
        s.#timer.refresh();
      }
    }
  }

  // `setStreamTimeout`: an idle clock that keeps nothing up, firing
  // `timeout` and doing nothing else.
  setTimeout(msecs: number, callback?: () => void): this {
    if (this.destroyed) return this;
    this.timeout = msecs;
    if (typeof msecs !== "number") throw invalidArgType("msecs", "number", msecs);
    if (msecs < 0 || !Number.isFinite(msecs)) throw outOfRange("msecs", "a non-negative finite number", msecs);
    if (msecs === 0) {
      this.#timerActive = false;
      if (this.#timer && this.#timerDelay < 1000) {
        clearTimeout(this.#timer);
        this.#timer = null;
        this.#timerDelay = 0;
      }
      if (callback !== undefined) this.removeListener("timeout", callback);
    } else {
      if (this.#timer && msecs >= 1000 && this.#timerDelay === msecs) {
        this.#timerActive = true;
        const now = uv.now();
        if (now - this.#timerAt >= 250) {
          this.#timer.refresh();
          this.#timerAt = now;
        }
      } else {
        if (this.#timer) clearTimeout(this.#timer);
        this.#timerDelay = msecs;
        this.#timerActive = true;
        this.#timerAt = msecs >= 1000 ? uv.now() : Date.now();
        this.#timer = setTimeout(() => this._onTimeout(), msecs);
        this.#timer.unref();
      }
      if (callback !== undefined) this.once("timeout", callback);
    }
    return this;
  }

  /// Fast internal helpers for `node:http` keep-alive idle timeouts, skipping
  /// `typeof`/`isFinite`/callback checks while preserving exact timer behavior.
  _clearKeepAliveTimeout(): void {
    if (this.destroyed) return;
    this.timeout = 0;
    this.#timerActive = false;
    if (this.#timer && this.#timerDelay < 1000) {
      clearTimeout(this.#timer);
      this.#timer = null;
      this.#timerDelay = 0;
    }
  }

  _setKeepAliveTimeout(msecs: number): void {
    if (this.destroyed) return;
    this.timeout = msecs;
    if (this.#timer && msecs >= 1000 && this.#timerDelay === msecs) {
      this.#timerActive = true;
      const now = uv.now();
      if (now - this.#timerAt >= 250) {
        this.#timer.refresh();
        this.#timerAt = now;
      }
    } else {
      if (this.#timer) clearTimeout(this.#timer);
      this.#timerDelay = msecs;
      this.#timerActive = true;
      this.#timerAt = msecs >= 1000 ? uv.now() : Date.now();
      this.#timer = setTimeout(() => this._onTimeout(), msecs);
      this.#timer.unref();
    }
  }

  _onTimeout(): void {
    if (!this.#timerActive) {
      this.#timer = null;
      this.#timerDelay = 0;
      return;
    }
    const handle = this.#handle;
    const last = this.#lastWriteQueueSize;
    if (last > 0 && handle) {
      // A write still going out is activity, which only a queue that has not
      // moved since the last check says is not happening.
      const size = handle.writeQueueSize;
      if (last !== size) {
        this.#lastWriteQueueSize = size;
        this._unrefTimer();
        return;
      }
    }
    this.emit("timeout");
  }

  setNoDelay(noDelay?: boolean): this {
    const enable = noDelay === undefined ? true : !!noDelay;
    const handle = this.#handle;
    if (!handle) {
      this.#setNoDelay = enable;
      return this;
    }
    if (enable !== this.#setNoDelay) {
      this.#setNoDelay = enable;
      handle.setNoDelay(enable);
    }
    return this;
  }

  setKeepAlive(enable?: boolean | SetKeepAliveOptions, initialDelay?: number): this {
    let on = false;
    let delayMs = initialDelay;
    if (typeof enable === "object" && enable !== null) {
      on = !!enable.enable;
      delayMs = enable.initialDelay;
    } else {
      on = !!enable;
    }
    const delay = ~~((delayMs ?? 0) / 1000);
    const handle = this.#handle;
    if (!handle) {
      this.#setKeepAlive = on;
      this.#keepAliveDelay = delay;
      return this;
    }
    if (on !== this.#setKeepAlive || (on && this.#keepAliveDelay !== delay)) {
      this.#setKeepAlive = on;
      this.#keepAliveDelay = delay;
      handle.setKeepAlive(on, delay);
    }
    return this;
  }

  setTypeOfService(tos: number): this {
    if (Number.isNaN(tos)) throw invalidArgType("tos", "number", tos);
    validateInt32(tos, "tos", 0, 255);
    const handle = this.#handle;
    if (!handle) {
      this.#setTOS = tos;
      return this;
    }
    if (tos !== this.#setTOS) {
      this.#setTOS = tos;
      const err = handle.setTypeOfService(tos);
      if (err) throw uv.errnoException(err, "setTypeOfService");
    }
    return this;
  }

  getTypeOfService(): number {
    const handle = this.#handle;
    if (!handle) return this.#setTOS ?? 0;
    const res = handle.getTypeOfService();
    if (res < 0) throw uv.errnoException(res, "getTypeOfService");
    return res;
  }

  ref(): this {
    const handle = this.#handle;
    if (!handle) {
      this.once("connect", () => this.ref());
      return this;
    }
    handle.ref();
    return this;
  }

  unref(): this {
    const handle = this.#handle;
    if (!handle) {
      this.once("connect", () => this.unref());
      return this;
    }
    handle.unref();
    return this;
  }

  #onRead(nread: number, buffer: Buffer): void {
    this._unrefTimer();
    if (nread > 0 && !this.destroyed) {
      const pr = _pushReadBuffer(this, buffer);
      const keep = pr === 2 ? _finishPushReadBuffer(this, this.#reading && !this.connecting && this.#handle !== null) : pr === 1;
      if (!keep) {
        this.#reading = false;
        const handle = this.#handle;
        if (handle && !this.destroyed) {
          const err = handle.readStop();
          if (err) this.destroy(uv.errnoException(err, "read"));
        }
      }
      return;
    }
    if (nread === 0) return;
    if (nread !== UV_EOF) {
      this.destroy(uv.errnoException(nread, "read"));
      return;
    }
    if (!this._readableState.endEmitted) {
      this.push(null);
      this.read(0);
    }
  }

  #onWrite(status: number): void {
    const cb = this.#writing;
    this.#writing = null;
    if (!cb) return;
    if (status < 0) {
      cb(uv.errnoException(status, "write"));
      return;
    }
    this._unrefTimer();
    this.#lastWriteQueueSize = 0;
    cb(null);
  }

  #tryReadStart(handle: StreamHandle): void {
    this.#reading = true;
    const err = handle.readStart();
    if (err) this.destroy(uv.errnoException(err, "read"));
  }

  override _read(_n: number): void {
    const handle = this.#handle;
    if (this.connecting || !handle) this.once("connect", () => this._read(_n));
    else if (!this.#reading) this.#tryReadStart(handle);
  }

  // `afterWriteDispatched`: a write the kernel took whole finishes here, one
  // that failed is its error here, and one that waits finishes in `onWrite`.
  #dispatched(ret: number, cb: Callback): void {
    if (ret < 0) cb(uv.errnoException(ret, "write"));
    else if (ret === 0) cb(null);
    else {
      this.#writing = cb;
      const handle = this.#handle;
      if (handle) this.#lastWriteQueueSize = handle.writeQueueSize;
    }
  }

  // `_writeGeneric`: a write before the connection is up waits for it, and
  // hears that it never came if the socket closes first.
  #writeGeneric(writev: boolean, data: string | Buffer, chunks: WriteChunk<Buffer>[], encoding: BufferEncoding, cb: Callback): void {
    if (this.connecting) {
      this._pendingData = writev ? chunks : data;
      this._pendingEncoding = encoding;
      const onClose = (): void => {
        cb(new NodeError("ERR_SOCKET_CLOSED_BEFORE_CONNECTION", "Socket closed before the connection was established"));
      };
      this.once("connect", () => {
        this.off("close", onClose);
        this.#writeGeneric(writev, data, chunks, encoding, cb);
      });
      this.once("close", onClose);
      return;
    }
    this._pendingData = null;
    this._pendingEncoding = "";
    const handle = this.#handle;
    if (!handle) {
      cb(new NodeError("ERR_SOCKET_CLOSED", "Socket is closed"));
      return;
    }
    this._unrefTimer();
    if (writev) {
      const buffers: Buffer[] = [];
      for (const { chunk, encoding: e } of chunks) {
        if (typeof chunk === "string") {
          if (chunk.length !== 0) buffers.push(Buffer.from(chunk, e as BufferEncoding));
        } else {
          buffers.push(chunk);
        }
      }
      this.#dispatched(handle.writev(buffers), cb);
    } else if (typeof data !== "string") {
      this.#dispatched(handle.writeBuffer(data), cb);
    } else if (encoding === "utf8" || encoding === "utf-8") {
      this.#dispatched(handle.writeUtf8String(data), cb);
    } else if (encoding === "latin1" || encoding === "binary") {
      this.#dispatched(handle.writeLatin1String(data), cb);
    } else {
      this.#dispatched(handle.writeBuffer(Buffer.from(data, encoding)), cb);
    }
  }

  override _write(chunk: string | Buffer, encoding: BufferEncoding, cb: Callback): void {
    this.#writeGeneric(false, chunk, emptyWriteChunks, encoding, cb);
  }

  /// Fast single-string write bypassing Writable buffering when the socket is
  /// completely idle; returns false to fall back to `this.write(...)`.
  // Like `_writeDirect`, but returns the synchronous status without requiring
  // a per-call callback closure: `0` = fully written, `< 0` = destroyed with
  // errno (caller receives error via `_lastDirectError`), `1` = not eligible
  // or partial write (caller should fall back to `_writeDirect` / `write`).
  _writeDirectSync(data: string, isLatin1: boolean): number {
    if (this.connecting || this.destroyed || this.#peerEnded || this.writableEnded) return 1;
    const handle = this.#handle;
    if (!handle || this.#writing !== null) return 1;
    const ws = this._writableState;
    if (ws.length !== 0 || ws.writing || ws.corked || ws.ending || ws.needDrain) return 1;
    this._unrefTimer();
    const ret = isLatin1 ? handle.writeLatin1String(data) : handle.writeUtf8String(data);
    if (ret === 0) return 0;
    if (ret < 0) return ret;
    this.cork();
    this.#lastWriteQueueSize = handle.writeQueueSize;
    return 2;
  }

  // Fused HTTP response direct write: combines ASCII header + ASCII body
  // (optionally chunked, no trailers) in C without JS string concatenation.
  // Returns `0` = fully written, `2` = partial write queued (socket corked),
  // `< 0` = errno, `1` = not eligible or C fallback (`3`) — nothing written.
  _writeHttpDirectSync(header: string, body: string, chunked: boolean, isLatin1: boolean): number {
    if (this.connecting || this.destroyed || this.#peerEnded || this.writableEnded) return 1;
    const handle = this.#handle;
    if (!handle || this.#writing !== null) return 1;
    const ws = this._writableState;
    if (ws.length !== 0 || ws.writing || ws.corked || ws.ending || ws.needDrain) return 1;
    const ret = handle.writeHttp(header, body, chunked, isLatin1);
    if (ret === 3) return 1;
    this._unrefTimer();
    if (ret === 0) return 0;
    if (ret < 0) return ret;
    this.cork();
    this.#lastWriteQueueSize = handle.writeQueueSize;
    return 2;
  }

  _attachDirectPending(cb: Callback): void {
    this.#writing = (err?: Error | null) => {
      cb(err);
      this.uncork();
    };
  }

  _failDirect(errno: number, cb: Callback): void {
    const er = uv.errnoException(errno, "write");
    process.nextTick(() => cb(er));
    this.destroy(er);
  }

  _writeDirect(data: string, isLatin1: boolean, cb: Callback): boolean {
    if (this.connecting || this.destroyed || this.#peerEnded || this.writableEnded) return false;
    const handle = this.#handle;
    if (!handle || this.#writing !== null) return false;
    const ws = this._writableState;
    if (ws.length !== 0 || ws.writing || ws.corked || ws.ending || ws.needDrain) return false;
    this._unrefTimer();
    const ret = isLatin1 ? handle.writeLatin1String(data) : handle.writeUtf8String(data);
    if (ret === 0) {
      process.nextTick(() => cb(null));
      return true;
    }
    if (ret < 0) {
      const er = uv.errnoException(ret, "write");
      process.nextTick(() => cb(er));
      this.destroy(er);
      return true;
    }
    // Partial kernel write: cork until `#onWrite` completes so any subsequent
    // writes queue in order behind this pending kernel write.
    this.cork();
    this.#writing = (err?: Error | null) => {
      cb(err);
      this.uncork();
    };
    this.#lastWriteQueueSize = handle.writeQueueSize;
    return true;
  }

  override _writev(chunks: WriteChunk<Buffer>[], cb: Callback): void {
    this.#writeGeneric(true, "", chunks, "utf8", cb);
  }

  // `writeAfterFIN`: once the other side has ended a socket that is not half
  // open, a write is node's `EPIPE` rather than a write.
  override write(chunk: Buffer | string | Uint8Array, encoding?: BufferEncoding | Callback | null, cb?: Callback): boolean {
    if (!this.#peerEnded || !this.writableEnded) return super.write(chunk, encoding, cb);
    const callback = typeof encoding === "function" ? encoding : cb;
    const er = new NodeError("EPIPE", "This socket has been ended by the other party");
    if (callback) process.nextTick(() => callback(er));
    this.destroy(er);
    return false;
  }

  override _final(cb: Callback): void {
    if (this.connecting) {
      this.once("connect", () => this._final(cb));
      return;
    }
    const handle = this.#handle;
    if (!handle) {
      cb(null);
      return;
    }
    const err = handle.shutdown(() => cb(null));
    if (err === 1 || err === UV_ENOTCONN) cb(null);
    else if (err !== 0) cb(uv.errnoException(err, "shutdown"));
  }

  destroySoon(): void {
    if (this.writable) this.end();
    if (this.writableFinished) this.destroy();
    else this.once("finish", () => this.destroy());
  }

  resetAndDestroy(): this {
    if (this.#handle) {
      if (this.connecting) this.once("connect", () => this.#reset());
      else this.#reset();
    } else {
      this.destroy(new NodeError("ERR_SOCKET_CLOSED", "Socket is closed"));
    }
    return this;
  }

  #resetting = false;

  #reset(): void {
    this.#resetting = true;
    this.destroy();
  }

  // The handle goes now and `close` follows once it has, a turn later, which
  // is where libuv's close callback runs node's.
  override _destroy(exception: Error | null, cb: Callback): void {
    this.connecting = false;
    for (let s: Socket | null = this; s !== null; s = s._parent) {
      s.#timerActive = false;
      s.#timerDelay = 0;
      if (s.#timer) {
        clearTimeout(s.#timer);
        s.#timer = null;
      }
    }
    const handle = this.#handle;
    if (handle) {
      const hadError = exception ? true : false;
      this.#bytesRead = handle.bytesRead;
      this.#bytesWritten = handle.bytesWritten;
      this.#reading = false;
      const emitClose = (): void => {
        this.emit("close", hadError);
      };
      if (this.#resetting) {
        this.#resetting = false;
        const err = handle.reset(emitClose);
        if (err) {
          handle.close(emitClose);
          this.emit("error", uv.errnoException(err, "reset"));
        }
      } else {
        handle.close(emitClose);
      }
      this.#handle = null;
      this.#sockname = null;
      cb(exception);
    } else {
      cb(exception);
      process.nextTick(() => this.emit("close"));
    }
    const server = this._server;
    if (server) {
      server._connections--;
      server._emitCloseIfDrained();
    }
  }

  connect(options: NetConnectOpts, connectionListener?: () => void): this;
  connect(port: number, host: string, connectionListener?: () => void): this;
  connect(port: number, connectionListener?: () => void): this;
  connect(path: string, connectionListener?: () => void): this;
  connect(arg0: number | string | NetConnectOpts, arg1?: string | (() => void), arg2?: () => void): this {
    const [options, cb] = normalizeConnect(arg0, arg1, arg2);
    return this.#connect(options, cb);
  }

  _connectNormalized(options: NetConnectOpts, cb: (() => void) | null): this {
    return this.#connect(options, cb);
  }

  #connect(options: NetConnectOpts, cb: (() => void) | null): this {
    if (cb !== null) this.once("connect", cb);
    if (this._parent?.connecting) return this;
    if (options.port === undefined && options.path == null) {
      throw new NodeTypeError("ERR_MISSING_ARGS", 'The "options" or "port" or "path" argument must be specified');
    }
    if (this.destroyed) {
      this.#handle = null;
      this.#peername = null;
      this.#sockname = null;
    }
    const path = options.path;
    const isPipe = !!path;
    if (!this.#handle) {
      this.#handle = isPipe ? pipe.create() : tcp.create();
      this.#initHandle();
    }
    this._unrefTimer();
    this.connecting = true;
    if (isPipe && path !== undefined) {
      if (typeof path !== "string") throw invalidArgType("options.path", "string", path);
      this.#internalConnect(path, 0, 0, "", 0);
    } else {
      this.#lookupAndConnect(options);
    }
    return this;
  }

  #lookupAndConnect(options: NetConnectOpts): void {
    const localAddress = options.localAddress;
    const localPort = options.localPort;
    const host = options.host || "localhost";
    if (host.includes("\u0000")) {
      throw invalidArgValue("options.host", host, "must be a string without null bytes");
    }
    if (localAddress && !isIP(localAddress)) {
      throw new NodeTypeError("ERR_INVALID_IP_ADDRESS", `Invalid IP address: ${localAddress}`);
    }
    if (localPort !== undefined && typeof localPort !== "number") throw invalidArgType("options.localPort", "number", localPort);
    let port = 0;
    if (options.port !== undefined) {
      const p = options.port;
      if (typeof p !== "number" && typeof p !== "string") throw invalidArgType("options.port", ["number", "string"], p);
      port = validatePort(p) | 0;
    }
    let autoSelectFamily = autoSelectFamilyDefault;
    if (options.autoSelectFamily != null) {
      if (typeof options.autoSelectFamily !== "boolean") throw invalidArgType("options.autoSelectFamily", "boolean", options.autoSelectFamily);
      autoSelectFamily = options.autoSelectFamily;
    }
    let attemptTimeout = autoSelectFamilyAttemptTimeoutDefault;
    if (options.autoSelectFamilyAttemptTimeout != null) {
      validateInt32(options.autoSelectFamilyAttemptTimeout, "options.autoSelectFamilyAttemptTimeout", 1);
      attemptTimeout = options.autoSelectFamilyAttemptTimeout < 10 ? 10 : options.autoSelectFamilyAttemptTimeout;
    }
    // A host that is already an address needs no lookup, and is connected
    // to on the next tick so a listener added after the call still hears.
    const addressType = isIP(host);
    if (addressType) {
      process.nextTick(() => {
        if (this.connecting) this.#internalConnect(host, port, addressType, localAddress ?? "", localPort ?? 0);
      });
      return;
    }
    const family = socketToDnsFamily(options.family);
    let hints = options.hints || 0;
    if (family !== 4 && family !== 6 && hints === 0) hints = dns.ADDRCONFIG;
    this._host = host;
    const custom = options.lookup;
    if (family !== 4 && family !== 6 && !localAddress && autoSelectFamily) {
      const done = (err: Error | null, addresses: dns.LookupAddress[]): void => {
        this.#afterLookupAll(err, addresses, host, options, port, localPort ?? 0, attemptTimeout);
      };
      if (custom) {
        custom(host, { family, hints, all: true }, (err, address, _family) => {
          done(err, typeof address === "string" ? [] : address);
        });
      } else {
        dns.lookup(host, { family, hints, all: true }, (err, addresses) => done(err, addresses));
      }
      return;
    }
    const done = (err: Error | null, ip: string, type: number): void => {
      this.emit("lookup", err, ip, type, host);
      if (!this.connecting) return;
      if (err) {
        process.nextTick(() => this.destroy(err));
      } else if (!isIP(ip)) {
        const e = new NodeTypeError("ERR_INVALID_IP_ADDRESS", `Invalid IP address: ${ip}`);
        process.nextTick(() => this.destroy(e));
      } else if (type !== 4 && type !== 6) {
        const e = new NodeTypeError("ERR_INVALID_ADDRESS_FAMILY", `Invalid address family: ${type} ${options.host}:${options.port}`);
        process.nextTick(() => this.destroy(e));
      } else {
        this._unrefTimer();
        this.#internalConnect(ip, port, type, localAddress ?? "", localPort ?? 0);
      }
    };
    if (custom) {
      custom(host, { family, hints }, (err, address, type) => {
        done(err, typeof address === "string" ? address : "", type ?? 0);
      });
    } else {
      dns.lookup(host, { family, hints }, (err, ip, type) => done(err, ip, type));
    }
  }

  // `lookupAndConnectMultiple`: every address the name has, the families
  // interleaved with the first one's family first, and each tried in turn
  // with `autoSelectFamilyAttemptTimeout` before the next is started.
  #afterLookupAll(
    err: Error | null,
    addresses: dns.LookupAddress[],
    host: string,
    options: NetConnectOpts,
    port: number,
    localPort: number,
    timeout: number,
  ): void {
    if (!this.connecting) return;
    if (err) {
      this.emit("lookup", err, undefined, undefined, host);
      process.nextTick(() => this.destroy(err));
      return;
    }
    const valid: dns.LookupAddress[][] = [[], []];
    const ips: string[][] = [[], []];
    let first = 0;
    for (const address of addresses) {
      this.emit("lookup", err, address.address, address.family, host);
      if (!this.connecting) return;
      if (isIP(address.address) && (address.family === 4 || address.family === 6)) {
        if (first === 0) first = address.family;
        const at = address.family === first ? 0 : 1;
        if (!ips[at]!.includes(address.address)) {
          valid[at]!.push(address);
          ips[at]!.push(address.address);
        }
      }
    }
    if (valid[0]!.length === 0 && valid[1]!.length === 0) {
      const head = addresses[0];
      if (head && !isIP(head.address)) {
        const e = new NodeTypeError("ERR_INVALID_IP_ADDRESS", `Invalid IP address: ${head.address}`);
        process.nextTick(() => this.destroy(e));
      } else if (head) {
        const e = new NodeTypeError("ERR_INVALID_ADDRESS_FAMILY", `Invalid address family: ${head.family} ${options.host}:${options.port}`);
        process.nextTick(() => this.destroy(e));
      }
      return;
    }
    const toAttempt: dns.LookupAddress[] = [];
    const most = Math.max(valid[0]!.length, valid[1]!.length);
    for (let i = 0; i < most; i++) {
      if (i < valid[0]!.length) toAttempt.push(valid[0]![i]!);
      if (i < valid[1]!.length) toAttempt.push(valid[1]![i]!);
    }
    if (toAttempt.length === 1) {
      const only = toAttempt[0]!;
      this._unrefTimer();
      this.#internalConnect(only.address, port, only.family, "", localPort);
      return;
    }
    this.autoSelectFamilyAttemptedAddresses = [];
    const context: MultipleConnect = { addresses: toAttempt, current: 0, port, localPort, timeout, timer: null, errors: [] };
    this._unrefTimer();
    this.#connectMultiple(context, false);
  }

  #bind(address: string, port: number, addressType: number): number {
    const handle = this.#handle!;
    let err = handle.bind(address || (addressType === 6 ? DEFAULT_IPV6_ADDR : DEFAULT_IPV4_ADDR), port, 0);
    if (err === 0 && port > 0 && handle.getsockname() === 0 && handle.sockPort !== port) err = UV_EADDRINUSE;
    return err;
  }

  #internalConnect(address: string, port: number, addressType: number, localAddress: string, localPort: number): void {
    const handle = this.#handle;
    if (!handle) return;
    if (localAddress || localPort) {
      const bound = localAddress || (addressType === 4 ? DEFAULT_IPV4_ADDR : DEFAULT_IPV6_ADDR);
      const err = this.#bind(bound, localPort, addressType);
      if (err) {
        this.destroy(uv.exceptionWithHostPort(err, "bind", bound, localPort));
        return;
      }
    }
    this.emit("connectionAttempt", address, port, addressType);
    let err: number;
    if (addressType === 6 || addressType === 4) {
      err = handle.connect(address, port, (status) => this.#afterConnect(status, address, port, addressType, localAddress, localPort));
    } else {
      err = handle.connectPath(address, (status) => this.#afterConnect(status, address, port, addressType, localAddress, localPort));
    }
    if (err) {
      const sock = this.#getsockname();
      const details = sock ? `${sock.address}:${sock.port}` : "";
      this.destroy(uv.exceptionWithHostPort(err, "connect", address, port, details));
    }
  }

  #connectMultiple(context: MultipleConnect, canceled: boolean): void {
    if (context.timer) clearTimeout(context.timer);
    context.timer = null;
    if (this.#aborted) return;
    if (canceled || context.current === context.addresses.length) {
      if (context.errors.length === 0) {
        this.destroy(new NodeError("ERR_SOCKET_CONNECTION_TIMEOUT", "Socket connection timeout"));
        return;
      }
      this.destroy(aggregateOf(context.errors));
      return;
    }
    const current = context.current++;
    if (current > 0) {
      this.#handle?.close(noop);
      this.#handle = tcp.create();
      this.#initHandle();
    }
    const handle = this.#handle!;
    const { address, family: addressType } = context.addresses[current]!;
    const port = context.port;
    if (context.localPort) {
      const bound = addressType === 4 ? DEFAULT_IPV4_ADDR : DEFAULT_IPV6_ADDR;
      const err = this.#bind(bound, context.localPort, addressType);
      if (err) {
        context.errors.push(uv.exceptionWithHostPort(err, "bind", bound, context.localPort));
        this.#connectMultiple(context, false);
        return;
      }
    }
    this.emit("connectionAttempt", address, port, addressType);
    this.autoSelectFamilyAttemptedAddresses.push(`${address}:${port}`);
    let finished = false;
    const err = handle.connect(address, port, (status) => {
      if (finished) return;
      finished = true;
      this.#afterConnectMultiple(context, current, handle, status, address, port, addressType);
    });
    if (err) {
      const sock = this.#getsockname();
      const details = sock ? `${sock.address}:${sock.port}` : "";
      const ex = uv.exceptionWithHostPort(err, "connect", address, port, details);
      context.errors.push(ex);
      this.emit("connectionAttemptFailed", address, port, addressType, ex);
      this.#connectMultiple(context, false);
      return;
    }
    if (current < context.addresses.length - 1) {
      context.timer = setTimeout(() => {
        if (finished) return;
        finished = true;
        this.emit("connectionAttemptTimeout", address, port, addressType);
        context.errors.push(uv.exceptionWithHostPort(UV_ETIMEDOUT, "connect", address, port));
        handle.close(noop);
        if (this.connecting) this.#connectMultiple(context, false);
      }, context.timeout);
    }
  }

  #afterConnectMultiple(
    context: MultipleConnect,
    current: number,
    handle: StreamHandle,
    status: number,
    address: string,
    port: number,
    addressType: number,
  ): void {
    if (context.timer) clearTimeout(context.timer);
    context.timer = null;
    if (status === 0 && current !== context.current - 1) {
      handle.close(noop);
      return;
    }
    if (status !== 0) {
      const ex = uv.exceptionWithHostPort(status, "connect", address, port);
      context.errors.push(ex);
      this.emit("connectionAttemptFailed", address, port, addressType, ex);
      if (this.connecting) this.#connectMultiple(context, status === UV_ECANCELED);
      return;
    }
    this.#afterConnect(status, address, port, addressType, "", context.localPort);
  }

  // `afterConnect`: the options a socket was given before it had a
  // descriptor reach the descriptor, then `connect` and `ready`, then the
  // first read.
  #afterConnect(status: number, address: string, port: number, addressType: number, localAddress: string, localPort: number): void {
    if (this.destroyed) return;
    this.connecting = false;
    this.#sockname = null;
    const handle = this.#handle;
    if (status === 0 && handle) {
      this._unrefTimer();
      if (this.#setNoDelay) handle.setNoDelay(true);
      if (this.#setKeepAlive) handle.setKeepAlive(true, this.#keepAliveDelay);
      const tos = this.#setTOS;
      if (tos !== undefined) {
        const err = handle.setTypeOfService(tos);
        if (err && err !== UV_EBADF) this.emit("error", uv.errnoException(err, "setTypeOfService"));
      }
      this.emit("connect");
      this.emit("ready");
      if (this.readable && !this.isPaused()) this.read(0);
      return;
    }
    const details = localAddress && localPort ? `${localAddress}:${localPort}` : "";
    const ex = uv.exceptionWithHostPort(status, "connect", address, port, details);
    this.emit("connectionAttemptFailed", address, port, addressType, ex);
    this.destroy(ex);
  }
}

interface MultipleConnect {
  addresses: dns.LookupAddress[];
  current: number;
  port: number;
  localPort: number;
  timeout: number;
  timer: NodeJS.Timeout | null;
  errors: Error[];
}

// node's `NodeAggregateError`: the errors of every address tried, under the
// first one's code.
function aggregateOf(errors: Error[]): Error {
  const e: NodeJS.ErrnoException = new AggregateError(errors);
  const first: NodeJS.ErrnoException | undefined = errors[0];
  e.code = first?.code;
  return e;
}

export const Stream = Socket;

// One map for the servers built on this one: `node:http`'s requests and the
// rest arrive on an `http.Server`, which is a `net.Server`.
export interface ServerEventMap {
  close: [];
  connection: [socket: Socket];
  error: [err: Error];
  listening: [];
  drop: [data?: DropArgument | undefined];
  request: [req: IncomingMessage, res: ServerResponse];
  checkContinue: [req: IncomingMessage, res: ServerResponse];
  checkExpectation: [req: IncomingMessage, res: ServerResponse];
  clientError: [err: Error, socket: Socket];
  connect: [req: IncomingMessage, socket: Socket, head: Buffer];
  upgrade: [req: IncomingMessage, socket: Socket, head: Buffer];
  dropRequest: [req: IncomingMessage, socket: Socket];
  timeout: [socket: Socket];
  secureConnection: [tlsSocket: TLSSocket];
  tlsClientError: [err: Error, tlsSocket: TLSSocket];
  keylog: [line: Buffer, tlsSocket: TLSSocket];
}

export class Server extends EventEmitter<ServerEventMap> {
  _connections = 0;
  _pipeName: string | undefined = undefined;
  _connectionKey = "";
  allowHalfOpen: boolean;
  pauseOnConnect: boolean;
  noDelay: boolean;
  keepAlive: boolean;
  keepAliveInitialDelay: number;
  highWaterMark: number;
  maxConnections: number | undefined = undefined;
  #handle: StreamHandle | null = null;
  #unref = false;
  #listeningId = 1;

  constructor(connectionListener?: (socket: Socket) => void);
  constructor(options?: ServerOpts, connectionListener?: (socket: Socket) => void);
  constructor(options?: ServerOpts | ((socket: Socket) => void), connectionListener?: (socket: Socket) => void) {
    super();
    let o: ServerOpts = {};
    if (typeof options === "function") {
      this.on("connection", options);
    } else {
      if (options) o = options;
      if (typeof connectionListener === "function") this.on("connection", connectionListener);
    }
    let delay = 0;
    if (o.keepAliveInitialDelay !== undefined) {
      if (typeof o.keepAliveInitialDelay !== "number") throw invalidArgType("options.keepAliveInitialDelay", "number", o.keepAliveInitialDelay);
      delay = o.keepAliveInitialDelay < 0 ? 0 : o.keepAliveInitialDelay;
    }
    let hwm = getDefaultHighWaterMark(false);
    if (o.highWaterMark !== undefined) {
      if (typeof o.highWaterMark !== "number") throw invalidArgType("options.highWaterMark", "number", o.highWaterMark);
      if (o.highWaterMark >= 0) hwm = o.highWaterMark;
    }
    this.allowHalfOpen = o.allowHalfOpen || false;
    this.pauseOnConnect = !!o.pauseOnConnect;
    this.noDelay = !!o.noDelay;
    this.keepAlive = !!o.keepAlive;
    this.keepAliveInitialDelay = ~~(delay / 1000);
    this.highWaterMark = hwm;
  }

  get _handle(): StreamHandle | null {
    return this.#handle;
  }

  get listening(): boolean {
    return !!this.#handle;
  }

  listen(port?: number, hostname?: string, backlog?: number, listeningListener?: () => void): this;
  listen(port?: number, hostname?: string, listeningListener?: () => void): this;
  listen(port?: number, backlog?: number, listeningListener?: () => void): this;
  listen(port?: number, listeningListener?: () => void): this;
  listen(path: string, backlog?: number, listeningListener?: () => void): this;
  listen(path: string, listeningListener?: () => void): this;
  listen(options: ListenOptions, listeningListener?: () => void): this;
  listen(
    arg0?: number | string | ListenOptions | (() => void) | null,
    arg1?: string | number | (() => void),
    arg2?: number | (() => void),
    arg3?: () => void,
  ): this {
    return this._listenAny(arg0, arg1, arg2, arg3);
  }

  // Every spelling `listen` takes at once, for a server that is a `Server`
  // inside another one and hands its own arguments on.
  _listenAny(
    arg0?: number | string | ListenOptions | (() => void) | null,
    arg1?: string | number | (() => void),
    arg2?: number | (() => void),
    arg3?: () => void,
  ): this {
    if (this.#handle) throw new NodeError("ERR_SERVER_ALREADY_LISTEN", "Listen method has been called more than once without closing.");
    let options: ListenOptions = {};
    let portGiven = false;
    if (typeof arg0 === "object" && arg0 !== null) options = arg0;
    else if (isPipeName(arg0)) options = { path: arg0 };
    else if (typeof arg0 === "number" || typeof arg0 === "string") {
      options = { port: arg0 };
      portGiven = true;
      if (typeof arg1 === "string") options.host = arg1;
    }
    const cb = typeof arg3 === "function" ? arg3 : typeof arg2 === "function" ? arg2 : typeof arg1 === "function" ? arg1 : typeof arg0 === "function" ? arg0 : null;
    if (cb !== null) this.once("listening", cb);
    // `(port, backlog)`, `(path, backlog)` or `(port, host, backlog)`.
    const backlogFromArgs = toNumber(typeof arg1 === "number" ? arg1 : false) || toNumber(typeof arg2 === "number" ? arg2 : false) || 0;
    let flags = 0;
    if (options.ipv6Only === true) flags |= UV_TCP_IPV6ONLY;
    if (options.reusePort === true) flags |= UV_TCP_REUSEPORT;
    this.#listeningId++;
    if (options.signal) this.#abortOn(options.signal);
    if (typeof options.fd === "number" && options.fd >= 0) {
      this.#setupListenHandle("", -1, 0, backlogFromArgs, options.fd, flags);
      return this;
    }
    if (arg0 === undefined || arg0 === null || typeof arg0 === "function" || ("port" in options && options.port === undefined && !portGiven)) {
      if (options.path === undefined) options.port = 0;
    }
    if (typeof options.port === "number" || typeof options.port === "string") {
      const port = validatePort(options.port, "options.port") | 0;
      const backlog = options.backlog || backlogFromArgs;
      if (options.host) this.#lookupAndListen(port, options.host, backlog, flags);
      else this.#setupListenHandle("", port, 4, backlog, -1, flags);
      return this;
    }
    if (options.path && isPipeName(options.path)) {
      const pipeName = (this._pipeName = options.path);
      const backlog = options.backlog || backlogFromArgs;
      this.#setupListenHandle(pipeName, -1, -1, backlog, -1, 0);
      const handle = this._handle;
      if (!handle) return this;
      let mode = 0;
      if (options.readableAll === true) mode |= 1;
      if (options.writableAll === true) mode |= 2;
      if (mode !== 0) {
        const err = handle.fchmod(mode);
        if (err) {
          handle.close(noop);
          this.#handle = null;
          throw uv.errnoException(err, "uv_pipe_chmod");
        }
      }
      return this;
    }
    if (!("port" in options) && !("path" in options)) {
      throw invalidArgValue("options", options, 'must have the property "port" or "path"');
    }
    throw invalidArgValue("options", options);
  }

  #abortOn(signal: AbortSignal): void {
    const onAborted = (): void => {
      this.close();
    };
    if (signal.aborted) process.nextTick(onAborted);
    else {
      signal.addEventListener("abort", onAborted, { once: true });
      this.once("close", () => signal.removeEventListener("abort", onAborted));
    }
  }

  // `lookupAndListen`: a host that is a name listens on the first of its
  // addresses that is not IPv6 link-local.
  #lookupAndListen(port: number, address: string, backlog: number, flags: number): void {
    const listeningId = this.#listeningId;
    dns.lookup(address, { all: true }, (err, addresses) => {
      if (listeningId !== this.#listeningId) return;
      if (err) {
        this.emit("error", err);
        return;
      }
      let chosen = addresses[0];
      for (const a of addresses) {
        if (!isIpv6LinkLocal(a.address)) {
          chosen = a;
          break;
        }
      }
      if (!chosen) return;
      this.#setupListenHandle(chosen.address, port, chosen.family || 4, backlog, -1, flags);
    });
  }

  // `createServerHandle`: a bound handle, or the errno binding it failed with.
  #createHandle(address: string, port: number, addressType: number, fd: number, flags: number): StreamHandle | number {
    let handle: StreamHandle;
    let isTCP = false;
    if (fd >= 0) {
      handle = pipe.open(fd);
    } else if (port === -1 && addressType === -1) {
      handle = pipe.create();
    } else {
      handle = tcp.create();
      isTCP = true;
    }
    let err = 0;
    if (fd < 0 && (address || port || isTCP)) {
      if (addressType === -1) {
        err = handle.bindPath(address);
      } else if (!address) {
        err = handle.bind(DEFAULT_IPV6_ADDR, port, flags);
        if (err) {
          handle.close(noop);
          return this.#createHandle(DEFAULT_IPV4_ADDR, port, 4, -1, flags);
        }
      } else {
        err = handle.bind(address, port, flags);
      }
    }
    if (err) {
      handle.close(noop);
      return err;
    }
    return handle;
  }

  #setupListenHandle(address: string, port: number, addressType: number, backlog: number, fd: number, flags: number): void {
    let rval: StreamHandle | number | null = null;
    if (!address && fd < 0 && addressType !== -1) {
      rval = this.#createHandle(DEFAULT_IPV6_ADDR, port, 6, fd, flags);
      if (typeof rval === "number") {
        rval = null;
        address = DEFAULT_IPV4_ADDR;
        addressType = 4;
      } else {
        address = DEFAULT_IPV6_ADDR;
        addressType = 6;
      }
    }
    if (rval === null) rval = this.#createHandle(address, port, addressType, fd, flags);
    if (typeof rval === "number") {
      const error = uv.uvExceptionWithHostPort(rval, "listen", address, port);
      process.nextTick(() => this.emit("error", error));
      return;
    }
    const handle = rval;
    this.#handle = handle;
    // A backlog of 511 is the kernel's 512 once it rounds up, as node passes.
    const err = handle.listen(backlog || 511, (status, client) => this.#onconnection(status, client));
    if (err) {
      const ex = uv.uvExceptionWithHostPort(err, "listen", address, port);
      handle.close(noop);
      this.#handle = null;
      process.nextTick(() => this.emit("error", ex));
      return;
    }
    this._connectionKey = `${addressType}:${address}:${port}`;
    if (this.#unref) handle.unref();
    process.nextTick(() => {
      if (this.#handle) this.emit("listening");
    });
  }

  #onconnection(status: number, client: StreamHandle): void {
    if (status < 0) {
      this.emit("error", uv.errnoException(status, "accept"));
      return;
    }
    if (this.maxConnections != null && this._connections >= this.maxConnections) {
      const data: DropArgument = {};
      if (client.getsockname() === 0) {
        data.localAddress = client.sockAddress;
        data.localPort = client.sockPort;
        data.localFamily = familyName(client.sockFamily);
      }
      if (client.getpeername() === 0) {
        data.remoteAddress = client.peerAddress;
        data.remotePort = client.peerPort;
        data.remoteFamily = familyName(client.peerFamily);
      }
      const dropped: [data?: DropArgument | undefined] = [data];
      this.emit("drop", ...dropped);
      client.close(noop);
      return;
    }
    const socket = new Socket(
      {
        allowHalfOpen: this.allowHalfOpen,
        readable: true,
        writable: true,
        readableHighWaterMark: this.highWaterMark,
        writableHighWaterMark: this.highWaterMark,
      },
      client,
      this.pauseOnConnect,
    );
    if (this.noDelay) socket.setNoDelay(true);
    if (this.keepAlive) socket.setKeepAlive(true, this.keepAliveInitialDelay * 1000);
    this._connections++;
    socket.server = this;
    socket._server = this;
    this.emit("connection", socket);
  }

  address(): AddressInfo | string | null {
    const handle = this.#handle;
    if (handle && !this._pipeName) {
      const err = handle.getsockname();
      if (err) throw uv.errnoException(err, "address");
      return { address: handle.sockAddress, family: familyName(handle.sockFamily), port: handle.sockPort };
    }
    if (this._pipeName) return this._pipeName;
    return null;
  }

  getConnections(cb: (error: Error | null, count: number) => void): this {
    const count = this._connections;
    process.nextTick(() => cb(null, count));
    return this;
  }

  close(callback?: (err?: Error) => void): this {
    this.#listeningId++;
    if (typeof callback === "function") {
      if (!this.#handle) {
        this.once("close", () => callback(new NodeError("ERR_SERVER_NOT_RUNNING", "Server is not running.")));
      } else {
        this.once("close", () => callback());
      }
    }
    const handle = this.#handle;
    if (handle) {
      handle.close(noop);
      this.#handle = null;
    }
    this._emitCloseIfDrained();
    return this;
  }

  async [Symbol.asyncDispose](): Promise<void> {
    if (!this.#handle) return;
    await new Promise<void>((resolve, reject) => {
      this.close((err) => (err ? reject(err) : resolve()));
    });
  }

  _emitCloseIfDrained(): void {
    if (this.#handle || this._connections) return;
    process.nextTick(() => this.emit("close"));
  }

  ref(): this {
    this.#unref = false;
    this.#handle?.ref();
    return this;
  }

  unref(): this {
    this.#unref = true;
    this.#handle?.unref();
    return this;
  }

  async *[Symbol.asyncIterator](): AsyncGenerator<Socket> {
    const queue: Socket[] = [];
    let closed = false;
    let notify: (() => void) | null = null;
    const wake = (): void => {
      if (notify) {
        const fn = notify;
        notify = null;
        fn();
      }
    };
    const onConn = (sock: Socket): void => {
      queue.push(sock);
      wake();
    };
    const onClose = (): void => {
      closed = true;
      wake();
    };
    this.on("connection", onConn);
    this.once("close", onClose);
    try {
      while (true) {
        if (queue.length > 0) {
          yield queue.shift()!;
          continue;
        }
        if (closed) break;
        await new Promise<void>((resolve) => {
          notify = resolve;
        });
      }
    } finally {
      this.off("connection", onConn);
      this.off("close", onClose);
    }
  }
}

function isIpv6LinkLocal(ip: string): boolean {
  if (!isIPv6(ip)) return false;
  const head = ip.toLowerCase();
  if (!head.startsWith("fe")) return false;
  const second = parseInt(head.slice(2, 4), 16);
  return (second & 0xc0) === 0x80;
}

export function createServer(connectionListener?: (socket: Socket) => void): Server;
export function createServer(options?: ServerOpts, connectionListener?: (socket: Socket) => void): Server;
export function createServer(options?: ServerOpts | ((socket: Socket) => void), connectionListener?: (socket: Socket) => void): Server {
  if (typeof options === "function") return new Server(options);
  return new Server(options, connectionListener);
}

export function connect(options: NetConnectOpts, connectionListener?: () => void): Socket;
export function connect(port: number, host?: string, connectionListener?: () => void): Socket;
export function connect(path: string, connectionListener?: () => void): Socket;
export function connect(arg0: number | string | NetConnectOpts, arg1?: string | (() => void), arg2?: () => void): Socket {
  const [options, cb] = normalizeConnect(arg0, arg1, arg2);
  const socket = new Socket(options);
  if (options.timeout) socket.setTimeout(options.timeout);
  return socket._connectNormalized(options, cb);
}

export const createConnection: typeof connect = connect;

interface BlockRule {
  kind: "address" | "range" | "subnet";
  family: IPVersion;
  start: number[];
  end: number[];
  text: string;
}

function parseIpv4Word(addr: string): number | null {
  const parts = addr.split(".");
  if (parts.length !== 4) return null;
  let out = 0;
  for (let i = 0; i < 4; i++) {
    const p = parts[i]!;
    if (p.length === 0 || (p.length > 1 && p[0] === "0")) return null;
    const n = Number(p);
    if (!Number.isInteger(n) || n < 0 || n > 255) return null;
    out = ((out * 256) + n) >>> 0;
  }
  return out;
}

function parseIpv6Words(addr: string): number[] | null {
  const zone = addr.indexOf("%");
  const clean = zone >= 0 ? addr.slice(0, zone) : addr;
  const halves = clean.split("::");
  if (halves.length > 2) return null;
  const parseSide = (s: string): number[] | null => {
    if (s === "") return [];
    const groups = s.split(":");
    const vals: number[] = [];
    for (let i = 0; i < groups.length; i++) {
      const g = groups[i]!;
      if (g.includes(".")) {
        if (i !== groups.length - 1) return null;
        const v4 = parseIpv4Word(g);
        if (v4 === null) return null;
        vals.push((v4 >>> 16) & 0xffff, v4 & 0xffff);
      } else {
        if (g.length === 0 || g.length > 4) return null;
        const n = parseInt(g, 16);
        if (!Number.isInteger(n) || n < 0 || n > 0xffff) return null;
        vals.push(n);
      }
    }
    return vals;
  };
  const left = parseSide(halves[0]!);
  if (left === null) return null;
  let groups16: number[];
  if (halves.length === 1) {
    if (left.length !== 8) return null;
    groups16 = left;
  } else {
    const right = parseSide(halves[1]!);
    if (right === null) return null;
    const missing = 8 - left.length - right.length;
    if (missing < 1) return null;
    groups16 = [...left];
    for (let i = 0; i < missing; i++) groups16.push(0);
    groups16.push(...right);
  }
  return [
    (((groups16[0]! << 16) | groups16[1]!) >>> 0),
    (((groups16[2]! << 16) | groups16[3]!) >>> 0),
    (((groups16[4]! << 16) | groups16[5]!) >>> 0),
    (((groups16[6]! << 16) | groups16[7]!) >>> 0),
  ];
}

function parseBlockAddr(
  input: string | SocketAddress,
  familyHint?: IPVersion,
): { family: IPVersion; canonical: string; words: number[] } {
  let addr: string;
  let family: IPVersion;
  if (input instanceof SocketAddress) {
    addr = input.address;
    family = input.family;
  } else {
    if (typeof input !== "string") throw invalidArgType("address", "string", input);
    const f = familyHint === undefined ? "ipv4" : String(familyHint).toLowerCase();
    if (f !== "ipv4" && f !== "ipv6") throw invalidArgValue("type", familyHint);
    family = f;
    addr = input;
  }
  const canon = canonical(addr, family === "ipv6" ? 6 : 4);
  if (canon === "") throw new NodeError("ERR_INVALID_IP_ADDRESS", `Invalid IP address: ${addr}`);
  if (family === "ipv4") {
    const v4 = parseIpv4Word(canon);
    if (v4 === null) throw new NodeError("ERR_INVALID_IP_ADDRESS", `Invalid IP address: ${addr}`);
    return { family: "ipv4", canonical: canon, words: [0, 0, 0x0000ffff, v4] };
  }
  const v6 = parseIpv6Words(canon);
  if (v6 === null) throw new NodeError("ERR_INVALID_IP_ADDRESS", `Invalid IP address: ${addr}`);
  return { family: "ipv6", canonical: canon, words: v6 };
}

function cmp128(a: number[], b: number[]): number {
  for (let i = 0; i < 4; i++) {
    if (a[i]! < b[i]!) return -1;
    if (a[i]! > b[i]!) return 1;
  }
  return 0;
}

function subnetBounds(words: number[], prefixBits: number): [number[], number[]] {
  const start: number[] = [0, 0, 0, 0];
  const end: number[] = [0, 0, 0, 0];
  let rem = prefixBits;
  for (let i = 0; i < 4; i++) {
    const w = words[i]!;
    if (rem >= 32) {
      start[i] = w;
      end[i] = w;
      rem -= 32;
    } else if (rem <= 0) {
      start[i] = 0;
      end[i] = 0xffffffff;
    } else {
      const mask = (0xffffffff << (32 - rem)) >>> 0;
      const inv = (~mask) >>> 0;
      start[i] = (w & mask) >>> 0;
      end[i] = (start[i]! | inv) >>> 0;
      rem = 0;
    }
  }
  return [start, end];
}

export class BlockList {
  #rules: BlockRule[] = [];

  static readonly PRIVATE_RANGES: readonly string[] = [
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "0.0.0.0/8",
    "127.0.0.0/8",
    "::1/128",
    "::/128",
    "169.254.0.0/16",
    "fe80::/10",
    "fc00::/7",
    "100.64.0.0/10",
    "198.18.0.0/15",
  ];

  static isBlockList(value: unknown): value is BlockList {
    return value instanceof BlockList;
  }

  get rules(): string[] {
    return this.#rules.map((r) => r.text);
  }

  get size(): number {
    return this.#rules.length;
  }

  addAddress(address: string | SocketAddress, type: IPVersion = "ipv4"): void {
    const parsed = parseBlockAddr(address, type);
    const label = parsed.family === "ipv6" ? "IPv6" : "IPv4";
    const text = `Address: ${label} ${parsed.canonical}`;
    if (this.#rules.some((r) => r.text === text)) return;
    this.#rules.push({ kind: "address", family: parsed.family, start: parsed.words, end: parsed.words, text });
  }

  addAddresses(addresses: Iterable<string | SocketAddress>, type: IPVersion = "ipv4"): void {
    for (const addr of addresses) this.addAddress(addr, type);
  }

  addRange(start: string | SocketAddress, end: string | SocketAddress, type: IPVersion = "ipv4"): void {
    const s = parseBlockAddr(start, type);
    const e = parseBlockAddr(end, type);
    if (s.family !== e.family) {
      throw new NodeError("ERR_INVALID_ARG_VALUE", "start and end addresses must have the same family");
    }
    if (cmp128(s.words, e.words) > 0) {
      throw new NodeError("ERR_INVALID_ARG_VALUE", "start must be less than or equal to end");
    }
    const label = s.family === "ipv6" ? "IPv6" : "IPv4";
    const text = `Range: ${label} ${s.canonical}-${e.canonical}`;
    if (this.#rules.some((r) => r.text === text)) return;
    this.#rules.push({ kind: "range", family: s.family, start: s.words, end: e.words, text });
  }

  addSubnet(net: string | SocketAddress, prefix: number, type: IPVersion = "ipv4"): void {
    const parsed = parseBlockAddr(net, type);
    const maxPrefix = parsed.family === "ipv6" ? 128 : 32;
    if (typeof prefix !== "number") throw invalidArgType("prefix", "number", prefix);
    if (!Number.isInteger(prefix) || prefix < 0 || prefix > maxPrefix) {
      throw outOfRange("prefix", `>= 0 && <= ${maxPrefix}`, prefix);
    }
    const bits = parsed.family === "ipv6" ? prefix : 96 + prefix;
    const [start, end] = subnetBounds(parsed.words, bits);
    const label = parsed.family === "ipv6" ? "IPv6" : "IPv4";
    const text = `Subnet: ${label} ${parsed.canonical}/${prefix}`;
    if (this.#rules.some((r) => r.text === text)) return;
    this.#rules.push({ kind: "subnet", family: parsed.family, start, end, text });
  }

  addCIDR(cidr: string): void {
    if (typeof cidr !== "string") throw invalidArgType("cidr", "string", cidr);
    const slash = cidr.lastIndexOf("/");
    if (slash <= 0 || slash === cidr.length - 1) throw invalidArgValue("cidr", cidr);
    const addr = cidr.slice(0, slash);
    const prefix = Number(cidr.slice(slash + 1));
    const fam: IPVersion = addr.includes(":") ? "ipv6" : "ipv4";
    this.addSubnet(addr, prefix, fam);
  }

  addCIDRs(cidrs: Iterable<string>): void {
    for (const c of cidrs) this.addCIDR(c);
  }

  removeAddress(address: string | SocketAddress, type: IPVersion = "ipv4"): boolean {
    const parsed = parseBlockAddr(address, type);
    const label = parsed.family === "ipv6" ? "IPv6" : "IPv4";
    const text = `Address: ${label} ${parsed.canonical}`;
    return this.#removeByText(text);
  }

  removeRange(start: string | SocketAddress, end: string | SocketAddress, type: IPVersion = "ipv4"): boolean {
    const s = parseBlockAddr(start, type);
    const e = parseBlockAddr(end, type);
    const label = s.family === "ipv6" ? "IPv6" : "IPv4";
    const text = `Range: ${label} ${s.canonical}-${e.canonical}`;
    return this.#removeByText(text);
  }

  removeSubnet(net: string | SocketAddress, prefix: number, type: IPVersion = "ipv4"): boolean {
    const parsed = parseBlockAddr(net, type);
    const label = parsed.family === "ipv6" ? "IPv6" : "IPv4";
    const text = `Subnet: ${label} ${parsed.canonical}/${prefix}`;
    return this.#removeByText(text);
  }

  removeCIDR(cidr: string): boolean {
    if (typeof cidr !== "string") throw invalidArgType("cidr", "string", cidr);
    const slash = cidr.lastIndexOf("/");
    if (slash <= 0 || slash === cidr.length - 1) throw invalidArgValue("cidr", cidr);
    const addr = cidr.slice(0, slash);
    const prefix = Number(cidr.slice(slash + 1));
    const fam: IPVersion = addr.includes(":") ? "ipv6" : "ipv4";
    return this.removeSubnet(addr, prefix, fam);
  }

  #removeByText(text: string): boolean {
    const idx = this.#rules.findIndex((r) => r.text === text);
    if (idx < 0) return false;
    this.#rules.splice(idx, 1);
    return true;
  }

  check(address: string | SocketAddress, type: IPVersion = "ipv4"): boolean {
    const parsed = parseBlockAddr(address, type);
    for (let i = 0; i < this.#rules.length; i++) {
      const r = this.#rules[i]!;
      if (cmp128(parsed.words, r.start) >= 0 && cmp128(parsed.words, r.end) <= 0) return true;
    }
    return false;
  }

  clear(): void {
    this.#rules.length = 0;
  }

  toJSON(): string[] {
    return this.rules;
  }

  fromJSON(data: string | readonly string[]): void {
    const list: unknown = typeof data === "string" ? JSON.parse(data) : data;
    if (!Array.isArray(list)) throw invalidArgType("data", "Array", data);
    for (const item of list) {
      if (typeof item !== "string") throw invalidArgType("rule", "string", item);
      if (item.startsWith("Address: ")) {
        const rest = item.slice(9).trim();
        const sp = rest.indexOf(" ");
        const fam: IPVersion = rest.slice(0, sp).toLowerCase() === "ipv6" ? "ipv6" : "ipv4";
        this.addAddress(rest.slice(sp + 1).trim(), fam);
      } else if (item.startsWith("Range: ")) {
        const rest = item.slice(7).trim();
        const sp = rest.indexOf(" ");
        const fam: IPVersion = rest.slice(0, sp).toLowerCase() === "ipv6" ? "ipv6" : "ipv4";
        const [a, b] = rest.slice(sp + 1).trim().split("-");
        if (a && b) this.addRange(a, b, fam);
      } else if (item.startsWith("Subnet: ")) {
        const rest = item.slice(8).trim();
        const sp = rest.indexOf(" ");
        const fam: IPVersion = rest.slice(0, sp).toLowerCase() === "ipv6" ? "ipv6" : "ipv4";
        const body = rest.slice(sp + 1).trim();
        const sl = body.lastIndexOf("/");
        if (sl > 0) this.addSubnet(body.slice(0, sl), Number(body.slice(sl + 1)), fam);
      }
    }
  }
}

export class BoundSocket {
  #handle: StreamHandle | null;
  #pipePath: string | null;
  #closed = false;

  constructor(handle?: StreamHandle | null, pipePath?: string | null) {
    this.#handle = handle ?? null;
    this.#pipePath = pipePath ?? null;
  }

  get isPipe(): boolean {
    return this.#pipePath !== null;
  }

  fd(): number {
    if (this.#closed || !this.#handle) return -1;
    return this.#handle.fd;
  }

  address(): AddressInfo | string | null {
    if (this.#closed) return null;
    if (this.#pipePath !== null) return this.#pipePath;
    if (!this.#handle) return null;
    if (this.#handle.getsockname() !== 0) return null;
    return {
      address: this.#handle.sockAddress,
      family: familyName(this.#handle.sockFamily),
      port: this.#handle.sockPort,
    };
  }

  close(): void {
    if (this.#closed) return;
    this.#closed = true;
    const h = this.#handle;
    this.#handle = null;
    if (h) h.close(noop);
  }

  [Symbol.dispose](): void {
    this.close();
  }
}

export const promises = {
  connect: netPromisesBinding.connect,
  listen: netPromisesBinding.listen,
  isIP,
  isIPv4,
  isIPv6,
  BlockList,
  SocketAddress,
};
