// `node:async_hooks` overlay over `ferrits:internal/async_hooks`.
// `AsyncLocalStorage` and `AsyncResource` live in `runtime/async.c`; this
// overlay provides `asyncWrapProviders`, `createHook`, `executionAsyncId`,
// `triggerAsyncId`, `executionAsyncResource`, and `AsyncResource.prototype.domain`.

export interface AsyncHookCallbacks {
  init?: (asyncId: number, type: string, triggerAsyncId: number, resource: unknown) => void;
  before?: (asyncId: number) => void;
  after?: (asyncId: number) => void;
  destroy?: (asyncId: number) => void;
  promiseResolve?: (asyncId: number) => void;
}

export class AsyncHook {
  private _enabled = false;
  readonly callbacks: AsyncHookCallbacks;

  constructor(callbacks: AsyncHookCallbacks) {
    this.callbacks = callbacks;
  }

  enable(): this {
    this._enabled = true;
    activeHooks.add(this);
    return this;
  }

  disable(): this {
    this._enabled = false;
    activeHooks.delete(this);
    return this;
  }

  get enabled(): boolean {
    return this._enabled;
  }
}

const activeHooks = new Set<AsyncHook>();
const rootResource: Record<string, unknown> = {};
let currentAsyncId = 1;
let currentTriggerAsyncId = 0;

export function createHook(callbacks: AsyncHookCallbacks): AsyncHook {
  return new AsyncHook(callbacks);
}

export function executionAsyncId(): number {
  return currentAsyncId;
}

export function triggerAsyncId(): number {
  return currentTriggerAsyncId;
}

export function executionAsyncResource(): Record<string, unknown> {
  return rootResource;
}

export const asyncWrapProviders = {
  NONE: 0,
  DIRHANDLE: 1,
  DNSCHANNEL: 2,
  ELDHISTOGRAM: 3,
  FILEHANDLE: 4,
  FILEHANDLECLOSEREQ: 5,
  BLOBREADER: 6,
  FSEVENTWRAP: 7,
  FSREQCALLBACK: 8,
  GLOBREQUEST: 9,
  FSREQPROMISE: 10,
  GETADDRINFOREQWRAP: 11,
  GETNAMEINFOREQWRAP: 12,
  HEAPSNAPSHOT: 13,
  HTTP2SESSION: 14,
  HTTP2STREAM: 15,
  HTTP2PING: 16,
  HTTP2SETTINGS: 17,
  HTTPINCOMINGMESSAGE: 18,
  HTTPCLIENTREQUEST: 19,
  LOCKS: 20,
  DTLS_ENDPOINT: 21,
  DTLS_SESSION: 22,
  JSSTREAM: 23,
  MESSAGEPORT: 24,
  PIPECONNECTWRAP: 25,
  PIPESERVERWRAP: 26,
  PIPEWRAP: 27,
  PROCESSWRAP: 28,
  PROMISE: 29,
  QUERYWRAP: 30,
  QUIC_ENDPOINT: 31,
  QUIC_LOGSTREAM: 32,
  QUIC_SESSION: 33,
  QUIC_STREAM: 34,
  QUIC_UDP: 35,
  SHUTDOWNWRAP: 36,
  SIGNALWRAP: 37,
  STATWATCHER: 38,
  STREAMPIPE: 39,
  TCPCONNECTWRAP: 40,
  TCPSERVERWRAP: 41,
  TCPWRAP: 42,
  TTYWRAP: 43,
  UDPSENDWRAP: 44,
  UDPWRAP: 45,
  SIGINTWATCHDOG: 46,
  WORKER: 47,
  WORKERCPUPROFILE: 48,
  WORKERCPUUSAGE: 49,
  WORKERHEAPPROFILE: 50,
  WORKERHEAPSNAPSHOT: 51,
  WORKERHEAPSTATISTICS: 52,
  WRITEWRAP: 53,
  ZLIB: 54,
  CHECKPRIMEREQUEST: 55,
  PBKDF2REQUEST: 56,
  KEYPAIRGENREQUEST: 57,
  KEYGENREQUEST: 58,
  KEYEXPORTREQUEST: 59,
  ARGON2REQUEST: 60,
  CIPHERREQUEST: 61,
  DERIVEBITSREQUEST: 62,
  HASHREQUEST: 63,
  RANDOMBYTESREQUEST: 64,
  RANDOMPRIMEREQUEST: 65,
  SCRYPTREQUEST: 66,
  SIGNREQUEST: 67,
  TLSWRAP: 68,
  VERIFYREQUEST: 69,
} as const;

declare global {
  interface AsyncResource {
    readonly domain: undefined;
  }
}

Object.defineProperty(AsyncResource.prototype, "domain", {
  get() {
    return undefined;
  },
});
