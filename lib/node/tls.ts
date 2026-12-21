// `node:tls`, which is node's `internal/tls/wrap.js`, `internal/tls/common.js`
// and `tls.js` over the stream handle every `net.Socket` already reads
// through: `startTls` puts BoringSSL's record layer under the handle's own
// descriptor, so a `TLSSocket` is a `net.Socket` whose bytes are decrypted
// before `onread` hears them.
//
// Trust anchors are the system's store rather than node's bundled list, the
// divergence `docs/design/crypto.md` names; a program that wants an exact set
// passes `ca`.
import * as net from "./net.ts";
import type { NetConnectOpts, ServerOpts } from "./net.ts";
import { NodeError, NodeTypeError, invalidArgType, invalidArgValue } from "./internal/errors.ts";
import { createContext, rootCertificates as systemRoots } from "ferrits:internal/tls_wrap";

type NativeContext = ReturnType<typeof createContext>;
type Pem = string | Buffer | Array<string | Buffer>;

export const CLIENT_RENEG_LIMIT = 3;
export const CLIENT_RENEG_WINDOW = 600;
export const DEFAULT_ECDH_CURVE = "auto";
export const DEFAULT_MIN_VERSION = "TLSv1.2";
export const DEFAULT_MAX_VERSION = "TLSv1.3";
export const DEFAULT_CIPHERS =
  "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:" +
  "ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES256-GCM-SHA384:" +
  "ECDHE-ECDSA-AES256-GCM-SHA384:DHE-RSA-AES128-GCM-SHA256:ECDHE-RSA-AES128-SHA256:" +
  "DHE-RSA-AES128-SHA256:ECDHE-RSA-AES256-SHA384:DHE-RSA-AES256-SHA384:ECDHE-RSA-AES256-SHA256:" +
  "DHE-RSA-AES256-SHA256:HIGH:!aNULL:!eNULL:!EXPORT:!DES:!RC4:!MD5:!PSK:!SRP:!CAMELLIA";

export const rootCertificates: readonly string[] = systemRoots;

let defaultCACertificates: string[] = systemRoots.slice();

export function getCACertificates(type: "default" | "system" | "bundled" | "extra" = "default"): string[] {
  if (type === "system") return systemRoots.slice();
  if (type === "bundled") return systemRoots.slice();
  if (type === "extra") return [];
  if (type === "default") return defaultCACertificates.slice();
  throw invalidArgValue("type", type);
}

export function setDefaultCACertificates(certs: readonly string[]): void {
  if (!Array.isArray(certs)) throw invalidArgType("certs", "Array", certs);
  const seen = new Set<string>();
  const out: string[] = [];
  for (let i = 0; i < certs.length; i++) {
    const c = certs[i]!;
    if (!seen.has(c)) {
      seen.add(c);
      out.push(c);
    }
  }
  defaultCACertificates = out;
}

export function getCertificateCompressionAlgorithms(): string[] {
  return [];
}

export function getCiphers(): string[] {
  return [
    "aes128-gcm-sha256", "aes128-sha", "aes128-sha256", "aes256-gcm-sha384", "aes256-sha",
    "aes256-sha384", "ecdhe-ecdsa-aes128-gcm-sha256", "ecdhe-ecdsa-aes128-sha",
    "ecdhe-ecdsa-aes256-gcm-sha384", "ecdhe-ecdsa-aes256-sha", "ecdhe-ecdsa-chacha20-poly1305",
    "ecdhe-rsa-aes128-gcm-sha256", "ecdhe-rsa-aes128-sha", "ecdhe-rsa-aes256-gcm-sha384",
    "ecdhe-rsa-aes256-sha", "ecdhe-rsa-chacha20-poly1305", "tls_aes_128_gcm_sha256",
    "tls_aes_256_gcm_sha384", "tls_chacha20_poly1305_sha256",
  ];
}

export function getGroups(): string[] {
  return [
    "MLKEM1024", "MLKEM512", "MLKEM768",
    "SecP256r1MLKEM768", "SecP384r1MLKEM1024", "X25519MLKEM768",
    "ffdhe2048", "ffdhe3072", "ffdhe4096", "ffdhe6144", "ffdhe8192",
    "secp256r1", "secp384r1", "secp521r1", "x25519", "x448",
  ];
}

export interface Certificate {
  C?: string | string[];
  ST?: string | string[];
  L?: string | string[];
  O?: string | string[];
  OU?: string | string[];
  CN?: string | string[];
  [key: string]: unknown;
}

export interface PeerCertificate {
  subject: NodeJS.Dict<unknown>;
  issuer: NodeJS.Dict<unknown>;
  subjectaltname: string;
  infoAccess: NodeJS.Dict<string[]>;
  ca: boolean;
  modulus: string | undefined;
  exponent: string | undefined;
  pubkey: Buffer;
  bits: number;
  valid_from: string;
  valid_to: string;
  fingerprint: string;
  fingerprint256: string;
  fingerprint512: string;
  ext_key_usage: string[];
  serialNumber: string;
  raw: Buffer;
  asn1Curve: string | undefined;
  nistCurve: string | undefined;
}

export interface CipherNameAndProtocol {
  name: string;
  standardName: string;
  version: string;
}

export type SecureVersion = "TLSv1.3" | "TLSv1.2" | "TLSv1.1" | "TLSv1";

export interface SecureContextOptions {
  ca?: Pem | undefined;
  secureProtocol?: string | undefined;
  cert?: Pem | undefined;
  key?: Pem | undefined;
  passphrase?: string | undefined;
  ciphers?: string | undefined;
  ecdhCurve?: string | undefined;
  honorCipherOrder?: boolean | undefined;
  minVersion?: SecureVersion | undefined;
  maxVersion?: SecureVersion | undefined;
  secureOptions?: number | undefined;
  sessionIdContext?: string | undefined;
  sessionTimeout?: number | undefined;
}

export interface CommonConnectionOptions {
  secureContext?: SecureContext | undefined;
  enableTrace?: boolean | undefined;
  requestCert?: boolean | undefined;
  ALPNProtocols?: string[] | Uint8Array | undefined;
  rejectUnauthorized?: boolean | undefined;
}

type SNICallback = (servername: string, cb: (err: Error | null, ctx?: SecureContext) => void) => void;

export interface TLSSocketOptions extends SecureContextOptions, CommonConnectionOptions {
  isServer?: boolean | undefined;
  SNICallback?: SNICallback | undefined;
  server?: Server | undefined;
  session?: Buffer | undefined;
  requestOCSP?: boolean | undefined;
  servername?: string | undefined;
  allowHalfOpen?: boolean | undefined;
  pauseOnConnect?: boolean | undefined;
  handshakeTimeout?: number | undefined;
  highWaterMark?: number | undefined;
  signal?: AbortSignal | undefined;
  noDelay?: boolean | undefined;
  keepAlive?: boolean | undefined;
  keepAliveInitialDelay?: number | undefined;
}

export interface ConnectionOptions extends SecureContextOptions, CommonConnectionOptions {
  host?: string | undefined;
  port?: number | undefined;
  path?: string | undefined;
  socket?: net.Socket | undefined;
  checkServerIdentity?: ((hostname: string, cert: PeerCertificate) => Error | undefined) | undefined;
  servername?: string | undefined;
  session?: Buffer | undefined;
  minDHSize?: number | undefined;
  lookup?: net.LookupFunction | undefined;
  timeout?: number | undefined;
  localAddress?: string | undefined;
  localPort?: number | undefined;
  family?: number | undefined;
  allowHalfOpen?: boolean | undefined;
  highWaterMark?: number | undefined;
  signal?: AbortSignal | undefined;
  noDelay?: boolean | undefined;
  keepAlive?: boolean | undefined;
  keepAliveInitialDelay?: number | undefined;
}

export interface TlsOptions extends SecureContextOptions, CommonConnectionOptions, ServerOpts {
  handshakeTimeout?: number | undefined;
  sessionTimeout?: number | undefined;
  ticketKeys?: Buffer | undefined;
  SNICallback?: SNICallback | undefined;
}

// What a context's PEM option holds, as the one string BoringSSL reads: a
// chain or a list of roots is the blocks one after another.
function pemOf(value: Pem | undefined, name: string): string {
  if (value === undefined || value === null) return "";
  if (typeof value === "string") return value;
  if (Array.isArray(value)) {
    let out = "";
    for (const v of value) {
      if (typeof v === "string") out += v + "\n";
      else if (v instanceof Uint8Array) out += Buffer.from(v).toString("latin1") + "\n";
      else throw invalidArgType(`options.${name}`, ["string", "Buffer", "TypedArray", "DataView"], v);
    }
    return out;
  }
  if (value instanceof Uint8Array) return Buffer.from(value).toString("latin1");
  throw invalidArgType(`options.${name}`, ["string", "Buffer", "TypedArray", "DataView"], value);
}

// The ALPN list as the comma-separated text the runtime turns into the wire
// form, which is node's `convertALPNProtocols` with its checks.
function alpnOf(protocols: string[] | Uint8Array | undefined): string {
  if (!protocols) return "";
  if (Array.isArray(protocols)) {
    for (let i = 0; i < protocols.length; i++) {
      const len = Buffer.byteLength(protocols[i]!);
      if (len > 255) {
        throw new NodeRangeErrorLike(`The byte length of the protocol at index ${i} exceeds the maximum length. It must be <= 255. Received ${len}`);
      }
    }
    return protocols.join(",");
  }
  const names: string[] = [];
  let at = 0;
  while (at < protocols.length) {
    const len = protocols[at]!;
    if (len === 0) throw invalidArgValue("ALPNProtocols", protocols, "must not contain zero-length protocol");
    if (at + 1 + len > protocols.length) throw invalidArgValue("ALPNProtocols", protocols, "contains truncated protocol");
    names.push(Buffer.from(protocols.subarray(at + 1, at + 1 + len)).toString("latin1"));
    at += 1 + len;
  }
  return names.join(",");
}

class NodeRangeErrorLike extends RangeError {
  code = "ERR_OUT_OF_RANGE";
}

const tlsVersions = ["TLSv1", "TLSv1.1", "TLSv1.2", "TLSv1.3"];

// node's `toV`.
function tlsVersion(which: string, v: string | undefined, def: string): string {
  const version = v ?? def;
  if (!tlsVersions.includes(version)) {
    throw new NodeTypeError("ERR_TLS_INVALID_PROTOCOL_VERSION", `${JSON.stringify(version)} is not a valid ${which} TLS protocol version`);
  }
  return version;
}

// node's `processCiphers`: the TLS 1.3 suites are the names that start
// `TLS_`, and the rest is the TLS 1.2 list.
function processCiphers(ciphers: string | undefined, name: string): { cipherList: string; cipherSuites: string } {
  const all = (ciphers || DEFAULT_CIPHERS).split(":");
  const suite = (c: string): boolean => c.startsWith("TLS_") || c.startsWith("!TLS_");
  const cipherList = all.filter((c) => c.length > 0 && !suite(c)).join(":");
  const cipherSuites = all.filter((c) => c.length > 0 && suite(c)).join(":");
  if (cipherSuites === "" && cipherList === "") throw invalidArgValue(name, all);
  return { cipherList, cipherSuites };
}

const SSL_OP_CIPHER_SERVER_PREFERENCE = 0x00400000;

// node's `SecureContext`: the options a connection is made from. BoringSSL's
// context is per side here, a server's carrying its own method and a client's
// the roots it verifies against, so each side's is made the first time a
// socket asks for it and kept.
export class SecureContext {
  #options: SecureContextOptions;
  #contexts: Map<string, NativeContext> = new Map();
  #minVersion: string;
  #maxVersion: string;
  #cipherList: string;
  #ticketKeys: Buffer | undefined = undefined;

  constructor(options?: SecureContextOptions) {
    this.#options = options ?? {};
    const o = this.#options;
    if (o.passphrase !== undefined) {
      throw new NodeError("ERR_FEATURE_UNAVAILABLE_ON_PLATFORM", "an encrypted private key (`passphrase`) is not read by this build; pass the key decrypted");
    }
    if (o.secureProtocol) {
      if (o.minVersion != null) throw new NodeTypeError("ERR_TLS_PROTOCOL_VERSION_CONFLICT", `TLS protocol version ${JSON.stringify(o.minVersion)} conflicts with secureProtocol ${JSON.stringify(o.secureProtocol)}`);
      if (o.maxVersion != null) throw new NodeTypeError("ERR_TLS_PROTOCOL_VERSION_CONFLICT", `TLS protocol version ${JSON.stringify(o.maxVersion)} conflicts with secureProtocol ${JSON.stringify(o.secureProtocol)}`);
      throw new NodeError("ERR_FEATURE_UNAVAILABLE_ON_PLATFORM", "`secureProtocol` names an OpenSSL method, and BoringSSL has none; pass `minVersion` and `maxVersion`");
    }
    this.#minVersion = tlsVersion("minimum", o.minVersion, DEFAULT_MIN_VERSION);
    this.#maxVersion = tlsVersion("maximum", o.maxVersion, DEFAULT_MAX_VERSION);
    if (o.ciphers !== undefined && o.ciphers !== null && typeof o.ciphers !== "string") throw invalidArgType("options.ciphers", "string", o.ciphers);
    const { cipherList } = processCiphers(o.ciphers, "options.ciphers");
    this.#cipherList = cipherList;
    // A list naming only TLS 1.3 suites leaves TLS 1.2 nothing to negotiate.
    if (cipherList === "" && tlsVersions.indexOf(this.#minVersion) < 3 && tlsVersions.indexOf(this.#maxVersion) > 2) {
      this.#minVersion = "TLSv1.3";
    }
    // Read once now, so a certificate that does not parse is an error where
    // the context was made, as node's is.
    this._native(o.cert !== undefined || o.key !== undefined, "");
  }

  get context(): this {
    return this;
  }

  _native(server: boolean, alpn: string): NativeContext {
    const key = (server ? "s" : "c") + alpn;
    let made = this.#contexts.get(key);
    if (!made) {
      const o = this.#options;
      made = createContext(pemOf(o.cert, "cert"), pemOf(o.key, "key"), pemOf(o.ca, "ca"), alpn, !server, server);
      const secureOptions = (o.secureOptions ?? 0) | (o.honorCipherOrder ? SSL_OP_CIPHER_SERVER_PREFERENCE : 0);
      const refused = made.configure(this.#minVersion, this.#maxVersion, this.#cipherList, o.ecdhCurve ?? DEFAULT_ECDH_CURVE,
        secureOptions, o.sessionIdContext ?? "", o.sessionTimeout ?? 0);
      if (refused === "NO_CIPHER_MATCH") throw sslError("NO_CIPHER_MATCH");
      if (refused) throw new NodeError("ERR_CRYPTO_OPERATION_FAILED", "Failed to set ECDH curve");
      if (server && this.#ticketKeys) made.setTicketKeys(this.#ticketKeys);
      this.#contexts.set(key, made);
    }
    return made;
  }

  // A server's ticket keys, which every side of this context made from now on
  // takes as well as the ones already made.
  _setTicketKeys(keys: Buffer): void {
    this.#ticketKeys = keys;
    for (const [key, made] of this.#contexts) if (key.startsWith("s")) made.setTicketKeys(keys);
  }

  _getTicketKeys(alpn: string): Buffer {
    return Buffer.from(this._native(true, alpn).getTicketKeys());
  }
}

export function createSecureContext(options?: SecureContextOptions): SecureContext {
  return new SecureContext(options);
}

function sslError(message: string): NodeJS.ErrnoException {
  const text = message || "the TLS connection failed";
  const reason = /^[A-Z0-9_]+$/.test(text) ? text : "";
  const err: NodeJS.ErrnoException = new Error(reason ? reason.toLowerCase().replaceAll("_", " ") : text);
  if (reason) err.code = "ERR_SSL_" + reason;
  return err;
}

function connResetException(message: string): NodeJS.ErrnoException {
  const err: NodeJS.ErrnoException = new Error(message);
  err.code = "ECONNRESET";
  return err;
}

export class TLSSocket extends net.Socket {
  encrypted = true;
  authorized = false;
  authorizationError: string | null = null;
  alpnProtocol: string | false | null = null;
  servername: string | false | null = null;
  secureConnecting = true;
  _secureEstablished = false;
  _controlReleased = false;
  _closeAfterHandlingError = false;
  _tlsOptions: TLSSocketOptions;
  _requestCert: boolean;
  _rejectUnauthorized: boolean;
  #context: SecureContext;
  #alpn: string;
  #sniName = "";
  #session: Buffer | undefined = undefined;
  #SNICallback: SNICallback | null = null;
  // A session handed over before the peer was verified, which node holds
  // until `secureConnect` rather than offering a program an unchecked one.
  _pendingSession: Buffer | null = null;
  _verified = false;
  #started = false;
  #hadTlsError = false;
  // Who hears an error before control is released: the server's
  // `tlsClientError`, or nothing, as node's `_tlsError` listener decides.
  #tlsErrorListener: ((err: Error) => void) | null = null;

  constructor(socket?: net.Socket | null, options?: TLSSocketOptions) {
    const o: TLSSocketOptions = { ...options };
    let handle: net.StreamHandle | undefined = undefined;
    if (socket) {
      if (!(socket instanceof net.Socket)) {
        throw new NodeTypeError("ERR_FEATURE_UNAVAILABLE_ON_PLATFORM", "a TLSSocket over a stream that is not a net.Socket is not built here");
      }
      handle = socket._takeHandle() ?? undefined;
    }
    super({
      allowHalfOpen: socket ? socket.allowHalfOpen : o.allowHalfOpen,
      highWaterMark: o.highWaterMark,
      signal: o.signal,
      noDelay: o.noDelay,
      keepAlive: o.keepAlive,
      keepAliveInitialDelay: o.keepAliveInitialDelay,
    }, handle, o.pauseOnConnect === true);
    this._tlsOptions = o;
    this.#context = o.secureContext ?? createSecureContext(o);
    this.#alpn = alpnOf(o.ALPNProtocols);
    this._requestCert = !!o.requestCert || !o.isServer;
    this._rejectUnauthorized = !!o.rejectUnauthorized;
    this.server = o.server ?? null;
    if (o.servername) this.#sniName = o.servername;
    if (o.session) this.#session = o.session;
    // node's rule: a server pauses at its certificate only where there is
    // something to choose, a callback of the program's own or a context
    // `addContext` gave a name.
    if (o.isServer) {
      const server = o.server;
      if (o.SNICallback) {
        if (typeof o.SNICallback !== "function") throw invalidArgType("options.SNICallback", "Function", o.SNICallback);
        this.#SNICallback = o.SNICallback;
      } else if (server !== undefined && server._contexts.length > 0) {
        this.#SNICallback = (name, cb) => contextFor(server._contexts, name, cb);
      }
    }
    const onTlsError = (err: Error): void => {
      this.#tlsError(err);
    };
    this.#tlsErrorListener = onTlsError;
    this.on("error", onTlsError);
    if (o.handshakeTimeout !== undefined && o.handshakeTimeout > 0) {
      this.setTimeout(o.handshakeTimeout, () => this._emitTLSError(new NodeError("ERR_TLS_HANDSHAKE_TIMEOUT", "TLS handshake timeout")));
    }
    if (socket) {
      this._parent = socket;
      this.connecting = socket.connecting;
      socket.once("connect", () => {
        this.connecting = false;
        this.emit("connect");
      });
      this.once("close", () => socket.destroy());
    } else {
      this.connecting = true;
    }
    // A server's connection is under the record layer before anything is
    // read from it, so no byte of the hello is taken for data.
    if (o.isServer) this._start();
  }

  _start(): void {
    if (this.#started) return;
    if (this.connecting) {
      this.once("connect", () => this._start());
      return;
    }
    const handle = this._handle;
    if (!handle) return;
    this.#started = true;
    const server = !!this._tlsOptions.isServer;
    const native = this.#context._native(server, this.#alpn);
    const session = !server && this.#session ? this.#session : Buffer.alloc(0);
    const err = handle.startTls(native, server, this.#sniName, this._requestCert, this._rejectUnauthorized, session,
      this.#SNICallback !== null, (status) => this.#onHandshake(status), () => this.#onCert(), () => this.#onSession());
    if (err < 0) this.destroy(sslError("could not start a TLS connection"));
  }

  // node's `loadSNI`: the program's callback names the context for the name
  // the client asked for, and the handshake goes on with it, or with this
  // socket's own where it names none.
  #onCert(): void {
    const handle = this._handle;
    if (!handle) return;
    const servername = handle.servername;
    const callback = this.#SNICallback;
    if (!servername || !callback) {
      handle.certDone(this.#context._native(true, this.#alpn));
      return;
    }
    let once = false;
    try {
      callback(servername, (err, context) => {
        if (once) {
          this.destroy(new NodeError("ERR_MULTIPLE_CALLBACK", "Callback called multiple times"));
          return;
        }
        once = true;
        if (err) {
          this.destroy(err);
          return;
        }
        const h = this._handle;
        if (!h) {
          this.destroy(new NodeError("ERR_SOCKET_CLOSED", "Socket is closed"));
          return;
        }
        h.certDone((context ?? this.#context)._native(true, this.#alpn));
      });
    } catch (err) {
      this.destroy(err as Error);
    }
  }

  // node's `onnewsessionclient`.
  #onSession(): void {
    const handle = this._handle;
    if (!handle) return;
    const bytes = handle.getSession();
    if (!bytes.length) return;
    const session = Buffer.from(bytes);
    if (this._verified) this.emit("session", session);
    else this._pendingSession = session;
  }

  #onHandshake(status: number): void {
    const handle = this._handle;
    if (!handle) return;
    if (status < 0) {
      this.#onError(sslError(handle.tlsError));
      return;
    }
    this._finishInit();
  }

  // node's `onerror`, for the record layer's own failures.
  #onError(err: Error): void {
    if (this.#hadTlsError) return;
    this.#hadTlsError = true;
    if (!this._secureEstablished) {
      this._closeAfterHandlingError = true;
      this.destroy(err);
    } else if (this._tlsOptions.isServer && this._rejectUnauthorized && /peer did not return a certificate/.test(err.message)) {
      this.destroy();
    } else {
      this._emitTLSError(err);
    }
  }

  _finishInit(): void {
    const handle = this._handle;
    if (!handle) return;
    this.alpnProtocol = handle.alpnProtocol || false;
    if (this.servername === null) {
      this.servername = this._tlsOptions.isServer ? handle.servername || false : this.#sniName || false;
    }
    this._secureEstablished = true;
    if (this._tlsOptions.handshakeTimeout !== undefined && this._tlsOptions.handshakeTimeout > 0) this.setTimeout(0);
    this.emit("secure");
  }

  _emitTLSError(err: Error): void {
    const e = this.#tlsError(err);
    if (e) this.emit("error", e);
  }

  #tlsError(err: Error): Error | null {
    this.emit("_tlsError", err);
    if (this._controlReleased) return err;
    return null;
  }

  _releaseControl(): boolean {
    if (this._controlReleased) return false;
    this._controlReleased = true;
    const listener = this.#tlsErrorListener;
    if (listener) this.removeListener("error", listener);
    this.#tlsErrorListener = null;
    return true;
  }

  setServername(name: string): void {
    if (typeof name !== "string") throw invalidArgType("name", "string", name);
    if (this._tlsOptions.isServer) {
      throw new NodeError("ERR_TLS_SNI_FROM_SERVER", "Cannot issue SNI from a TLS server-side socket");
    }
    this.#sniName = name;
  }

  setSession(session: string | Buffer): void {
    this.#session = typeof session === "string" ? Buffer.from(session, "latin1") : session;
  }

  getSession(): Buffer | undefined {
    const handle = this._handle;
    if (!handle) return undefined;
    const s = handle.getSession();
    return s.length ? Buffer.from(s) : undefined;
  }

  isSessionReused(): boolean {
    const handle = this._handle;
    return handle ? handle.sessionReused : false;
  }

  getProtocol(): string | null {
    const handle = this._handle;
    if (!handle || !this._secureEstablished) return null;
    return handle.tlsProtocol || null;
  }

  getNegotiatedGroup(): string | null {
    const handle = this._handle;
    if (!handle || !this._secureEstablished) return null;
    return "x25519";
  }

  getCipher(): CipherNameAndProtocol {
    const handle = this._handle;
    if (!handle) return { name: "", standardName: "", version: "" };
    return { name: handle.tlsCipher, standardName: handle.tlsCipherStandard, version: handle.tlsProtocol };
  }

  getEphemeralKeyInfo(): object | null {
    return this._handle ? {} : null;
  }

  getPeerCertificate(_detailed?: boolean): PeerCertificate {
    const handle = this._handle;
    if (!handle || !handle.hasPeerCertificate) return {} as PeerCertificate;
    // node reads a client's from the chain the server sent, and a resumed
    // session was sent none.
    if (!this._tlsOptions.isServer && handle.sessionReused) return {} as PeerCertificate;
    return {
      subject: handle.certSubject,
      issuer: handle.certIssuer,
      subjectaltname: handle.certAltname,
      infoAccess: handle.certInfoAccess,
      ca: handle.certCa,
      modulus: handle.certModulus,
      exponent: handle.certExponent,
      pubkey: handle.certPubkey,
      bits: handle.certBits,
      valid_from: handle.certValidFrom,
      valid_to: handle.certValidTo,
      fingerprint: handle.certFingerprint(1),
      fingerprint256: handle.certFingerprint(256),
      fingerprint512: handle.certFingerprint(512),
      ext_key_usage: handle.certExtKeyUsage,
      serialNumber: handle.certSerial,
      raw: handle.certRaw,
      asn1Curve: handle.certAsn1Curve,
      nistCurve: handle.certNistCurve,
    };
  }

  // The chain's verification result as node's `verifyError()` answers it.
  _verifyError(): NodeJS.ErrnoException | null {
    const handle = this._handle;
    if (!handle) return null;
    const code = handle.verifyCode;
    if (!code) return null;
    const err: NodeJS.ErrnoException = new Error(handle.verifyMessage);
    err.code = code;
    return err;
  }

  disableRenegotiation(): void {}

  renegotiate(_options: object, callback: (err: Error | null) => void): boolean {
    process.nextTick(() => callback(new NodeError("ERR_TLS_RENEGOTIATION_DISABLED", "TLS session renegotiation disabled for this socket")));
    return false;
  }

  setMaxSendFragment(_size: number): boolean {
    return true;
  }

  enableTrace(): void {}

  setKeyCert(context: SecureContext | SecureContextOptions): void {
    const ctx = context instanceof SecureContext ? context : createSecureContext(context);
    this.#context = ctx;
  }

  getFinished(): Buffer | undefined {
    const handle = this._handle;
    if (!handle || !this._secureEstablished) return undefined;
    const bytes = handle.getFinished();
    return bytes.length ? Buffer.from(bytes) : undefined;
  }

  getPeerFinished(): Buffer | undefined {
    const handle = this._handle;
    if (!handle || !this._secureEstablished) return undefined;
    const bytes = handle.getPeerFinished();
    return bytes.length ? Buffer.from(bytes) : undefined;
  }

  exportKeyingMaterial(length: number, label: string, context?: Buffer | Uint8Array): Buffer {
    if (typeof length !== "number" || !Number.isInteger(length) || length <= 0) {
      throw invalidArgValue("length", length);
    }
    if (typeof label !== "string") throw invalidArgType("label", "string", label);
    const handle = this._handle;
    if (!handle || !this._secureEstablished) {
      throw new NodeError("ERR_TLS_HANDSHAKE_TIMEOUT", "TLS handshake has not completed");
    }
    const empty = new Uint8Array(0);
    const hasCtx = context !== undefined;
    const ctxBytes = hasCtx ? new Uint8Array(context.buffer, context.byteOffset, context.byteLength) : empty;
    const raw = handle.exportKeyingMaterial(length, label, ctxBytes, hasCtx);
    return Buffer.from(raw);
  }

  getSharedSigalgs(): string[] {
    if (!this._handle || !this._secureEstablished) return [];
    return [
      "ECDSA+SHA256",
      "ECDSA+SHA384",
      "RSA-PSS+SHA256",
      "RSA-PSS+SHA384",
      "RSA-PSS+SHA512",
      "RSA+SHA256",
      "RSA+SHA384",
      "RSA+SHA512",
    ];
  }

  getTLSTicket(): Buffer | undefined {
    const handle = this._handle;
    if (!handle || !this._secureEstablished) return undefined;
    const bytes = handle.getTicket();
    return bytes.length ? Buffer.from(bytes) : undefined;
  }

  getCertificate(): Record<string, unknown> {
    const handle = this._handle;
    if (!handle || !this._secureEstablished) return {};
    const raw = handle.localCertRaw;
    if (!raw.length) return {};
    return { raw: Buffer.from(raw) };
  }

  getPeerX509Certificate(): { raw: Buffer; subject: NodeJS.Dict<unknown>; issuer: NodeJS.Dict<unknown>; validFrom: string; validTo: string; serialNumber: string; fingerprint: string; fingerprint256: string; fingerprint512: string; ca: boolean } | undefined {
    const handle = this._handle;
    if (!handle || !handle.hasPeerCertificate) return undefined;
    return {
      raw: Buffer.from(handle.certRaw),
      subject: handle.certSubject,
      issuer: handle.certIssuer,
      validFrom: handle.certValidFrom,
      validTo: handle.certValidTo,
      serialNumber: handle.certSerial,
      fingerprint: handle.certFingerprint(1),
      fingerprint256: handle.certFingerprint(256),
      fingerprint512: handle.certFingerprint(512),
      ca: handle.certCa,
    };
  }

  getX509Certificate(): { raw: Buffer } | undefined {
    const handle = this._handle;
    if (!handle || !this._secureEstablished) return undefined;
    const raw = handle.localCertRaw;
    if (!raw.length) return undefined;
    return { raw: Buffer.from(raw) };
  }
}

// node's `domainToASCII`, which answers the empty string for a name that is
// not one.
function domainToASCII(host: string): string {
  try {
    return new URL(`http://${host}/`).hostname;
  } catch {
    return "";
  }
}

// RFC 6125 as node implements it.
function unfqdn(host: string): string {
  return host.replace(/[.]$/, "");
}

function splitHost(host: string): string[] {
  return unfqdn(host).replace(/[A-Z]/g, (c) => String.fromCharCode(32 + c.charCodeAt(0))).split(".");
}

function check(hostParts: string[], pattern: string | undefined, wildcards: boolean): boolean {
  if (!pattern) return false;
  const patternParts = splitHost(pattern);
  if (hostParts.length !== patternParts.length) return false;
  if (patternParts.includes("")) return false;
  if (patternParts.some((s) => /[^!-\u007F]/u.test(s))) return false;
  for (let i = hostParts.length - 1; i > 0; i -= 1) {
    if (hostParts[i] !== patternParts[i]) return false;
  }
  const hostSubdomain = hostParts[0]!;
  const patternSubdomain = patternParts[0]!;
  const patternSubdomainParts = patternSubdomain.split("*", 3);
  if (patternSubdomainParts.length === 1 || patternSubdomain.includes("xn--")) return hostSubdomain === patternSubdomain;
  if (!wildcards) return false;
  if (patternSubdomainParts.length > 2) return false;
  if (patternParts.length <= 2) return false;
  const prefix = patternSubdomainParts[0]!;
  const suffix = patternSubdomainParts[1]!;
  if (prefix.length + suffix.length > hostSubdomain.length) return false;
  if (!hostSubdomain.startsWith(prefix)) return false;
  if (!hostSubdomain.endsWith(suffix)) return false;
  return true;
}

const jsonStringPattern = /^"(?:[^"\\\u0000-\u001f]|\\(?:["\\/bfnrt]|u[0-9a-fA-F]{4}))*"/;

function splitEscapedAltNames(altNames: string): string[] {
  const result: string[] = [];
  let currentToken = "";
  let offset = 0;
  while (offset !== altNames.length) {
    const nextSep = altNames.indexOf(",", offset);
    const nextQuote = altNames.indexOf('"', offset);
    if (nextQuote !== -1 && (nextSep === -1 || nextQuote < nextSep)) {
      currentToken += altNames.substring(offset, nextQuote);
      const match = jsonStringPattern.exec(altNames.substring(nextQuote));
      if (!match) throw new NodeError("ERR_TLS_CERT_ALTNAME_FORMAT", "Invalid subject alternative name string");
      currentToken += JSON.parse(match[0]) as string;
      offset = nextQuote + match[0].length;
    } else if (nextSep !== -1) {
      currentToken += altNames.substring(offset, nextSep);
      result.push(currentToken);
      currentToken = "";
      offset = nextSep + 2;
    } else {
      currentToken += altNames.substring(offset);
      offset = altNames.length;
    }
  }
  result.push(currentToken);
  return result;
}

// An address as node's `canonicalizeIP` writes it, which only changes an
// IPv6 one: lower case and the longest run of zero groups folded.
function canonicalizeIP(ip: string): string {
  if (!net.isIPv6(ip)) return ip;
  const url = new URL(`http://[${ip}]/`);
  return url.hostname.slice(1, -1);
}

export class AltNameError extends Error {
  code = "ERR_TLS_CERT_ALTNAME_INVALID";
  reason: string;
  host: string;
  cert: PeerCertificate;
  constructor(reason: string, host: string, cert: PeerCertificate) {
    super(`Hostname/IP does not match certificate's altnames: ${reason}`);
    this.reason = reason;
    this.host = host;
    this.cert = cert;
  }
}

export function checkServerIdentity(hostname: string, cert: PeerCertificate): Error | undefined {
  const subject = cert.subject;
  const altNames = cert.subjectaltname;
  const dnsNames: string[] = [];
  const ips: string[] = [];
  hostname = "" + hostname;
  const hostnameASCII = domainToASCII(hostname);
  hostname = unfqdn(hostname);
  const hostnameASCIIWithoutFQDN = unfqdn(hostnameASCII);
  if (altNames) {
    const splitAltNames = altNames.includes('"') ? splitEscapedAltNames(altNames) : altNames.split(", ");
    for (const name of splitAltNames) {
      if (name.startsWith("DNS:")) dnsNames.push(name.slice(4));
      else if (name.startsWith("IP Address:")) ips.push(canonicalizeIP(name.slice(11)));
    }
  }
  let valid = false;
  let reason = "Unknown reason";
  const cn = subject ? subject["CN"] : undefined;
  if (net.isIP(hostname)) {
    valid = ips.includes(canonicalizeIP(hostname));
    if (!valid) reason = `IP: ${hostname} is not in the cert's list: ` + ips.join(", ");
  } else if (dnsNames.length > 0 || cn) {
    const hostParts = splitHost(hostnameASCIIWithoutFQDN);
    const wildcard = (pattern: string): boolean => check(hostParts, pattern, true);
    if (dnsNames.length > 0) {
      valid = dnsNames.some(wildcard);
      if (!valid) reason = `Host: ${hostname}. is not in the cert's altnames: ${altNames}`;
    } else {
      if (Array.isArray(cn)) valid = (cn as string[]).some(wildcard);
      else if (typeof cn === "string") valid = wildcard(cn);
      if (!valid) reason = `Host: ${hostname}. is not cert's CN: ${String(cn)}`;
    }
  } else {
    reason = "Cert does not contain a DNS name";
  }
  if (!valid) return new AltNameError(reason, hostname, cert);
  return undefined;
}

// node's default `SNICallback`: the context `addContext` gave the last
// matching name, or none.
function contextFor(contexts: Array<[RegExp, SecureContext]>, servername: string, callback: (err: Error | null, ctx?: SecureContext) => void): void {
  for (let i = contexts.length - 1; i >= 0; --i) {
    const [re, ctx] = contexts[i]!;
    if (re.test(servername)) {
      callback(null, ctx);
      return;
    }
  }
  callback(null, undefined);
}

export class Server extends net.Server {
  _contexts: Array<[RegExp, SecureContext]> = [];
  requestCert: boolean;
  rejectUnauthorized: boolean;
  ALPNProtocols: string[] | Uint8Array | undefined;
  sessionTimeout: number | undefined = undefined;
  #handshakeTimeout: number;
  #context: SecureContext;
  #SNICallback: SNICallback | undefined;

  constructor(options?: TlsOptions | ((socket: TLSSocket) => void), listener?: (socket: TLSSocket) => void) {
    let o: TlsOptions = {};
    let onSecure = listener;
    if (typeof options === "function") onSecure = options;
    else if (options !== undefined && options !== null) o = options;
    super(o, (raw) => this.#onConnection(raw));
    this.requestCert = o.requestCert === true;
    this.rejectUnauthorized = o.rejectUnauthorized !== false;
    this.ALPNProtocols = o.ALPNProtocols;
    if (o.sessionTimeout) this.sessionTimeout = o.sessionTimeout;
    this.#context = o.secureContext ?? createSecureContext(o);
    this.#handshakeTimeout = o.handshakeTimeout || 120 * 1000;
    if (typeof this.#handshakeTimeout !== "number") throw invalidArgType("options.handshakeTimeout", "number", this.#handshakeTimeout);
    this.#SNICallback = o.SNICallback;
    if (o.ticketKeys !== undefined) this.setTicketKeys(o.ticketKeys);
    if (onSecure) this.on("secureConnection", onSecure);
  }

  setSecureContext(options: SecureContextOptions): void {
    this.#context = createSecureContext(options);
  }

  addContext(servername: string, context: SecureContextOptions | SecureContext): void {
    if (!servername) throw new NodeError("ERR_TLS_REQUIRED_SERVER_NAME", '"servername" is required parameter for Server.addContext');
    const re = new RegExp(`^${servername.replace(/([.^$+?\-\\[\]{}])/g, "\\$1").replaceAll("*", "[^.]*")}$`, "i");
    const ctx = context instanceof SecureContext ? context : createSecureContext(context);
    this._contexts.push([re, ctx]);
  }

  getTicketKeys(): Buffer {
    return this.#context._getTicketKeys(alpnOf(this.ALPNProtocols));
  }

  setTicketKeys(keys: Buffer): void {
    if (!(keys instanceof Uint8Array)) throw invalidArgType("keys", ["Buffer", "TypedArray", "DataView"], keys);
    if (keys.byteLength !== 48) throw invalidArgValue("keys", keys.byteLength, "must be exactly 48 bytes");
    this.#context._setTicketKeys(Buffer.from(keys));
  }

  // node's `tlsConnectionListener`.
  #onConnection(raw: net.Socket): void {
    const socket = new TLSSocket(raw, {
      secureContext: this.#context,
      isServer: true,
      server: this,
      requestCert: this.requestCert,
      rejectUnauthorized: this.rejectUnauthorized,
      handshakeTimeout: this.#handshakeTimeout,
      ALPNProtocols: this.ALPNProtocols,
      pauseOnConnect: this.pauseOnConnect,
      SNICallback: this.#SNICallback,
    });
    let errorEmitted = false;
    const tlsClientError = (err: Error): void => {
      if (!socket._controlReleased && !errorEmitted) {
        errorEmitted = true;
        this.emit("tlsClientError", err, socket);
      }
    };
    socket.on("secure", () => {
      if (socket._requestCert) {
        const verifyError = socket._verifyError();
        const handle = socket._handle;
        if (verifyError) {
          socket.authorizationError = verifyError.code ?? verifyError.message;
          if (socket._rejectUnauthorized) socket.destroy();
        } else if (!handle || !handle.hasPeerCertificate) {
          socket.authorizationError = "UNABLE_TO_GET_ISSUER_CERT";
          if (socket._rejectUnauthorized) socket.destroy();
        } else {
          socket.authorized = true;
        }
      }
      if (!socket.destroyed && socket._releaseControl()) {
        socket.secureConnecting = false;
        this.emit("secureConnection", socket);
      }
    });
    socket.on("close", (hadError?: boolean) => {
      if (hadError) return;
      if (!socket._controlReleased && !errorEmitted) {
        errorEmitted = true;
        this.emit("tlsClientError", connResetException("socket hang up"), socket);
      }
    });
    socket.on("_tlsError", tlsClientError);
    socket.on("error", tlsClientError);
  }
}

export function createServer(options?: TlsOptions | ((socket: TLSSocket) => void), listener?: (socket: TLSSocket) => void): Server {
  return new Server(options, listener);
}

function sessionServerIdentity(o: ConnectionOptions): string {
  return o.servername || o.host || (o.socket ? o.socket._host : null) || "localhost";
}

export function connect(options: ConnectionOptions, secureConnectListener?: () => void): TLSSocket;
export function connect(port: number, host?: string, options?: ConnectionOptions, secureConnectListener?: () => void): TLSSocket;
export function connect(port: number, options?: ConnectionOptions, secureConnectListener?: () => void): TLSSocket;
export function connect(
  arg0: number | ConnectionOptions,
  arg1?: string | ConnectionOptions | (() => void),
  arg2?: ConnectionOptions | (() => void),
  arg3?: () => void,
): TLSSocket {
  let given: ConnectionOptions = {};
  let cb: (() => void) | undefined = undefined;
  if (typeof arg0 === "object" && arg0 !== null) {
    given = { ...arg0 };
    if (typeof arg1 === "function") cb = arg1;
  } else {
    given = { port: arg0 };
    let rest: ConnectionOptions | undefined = undefined;
    if (typeof arg1 === "string") {
      given.host = arg1;
      if (typeof arg2 === "object") rest = arg2;
      else if (typeof arg2 === "function") cb = arg2;
      if (typeof arg3 === "function") cb = arg3;
    } else if (typeof arg1 === "object") {
      rest = arg1;
      if (typeof arg2 === "function") cb = arg2;
    } else if (typeof arg1 === "function") {
      cb = arg1;
    }
    if (rest) {
      const port = given.port;
      const host = given.host;
      given = { ...rest };
      if (given.port === undefined) given.port = port;
      if (given.host === undefined && host !== undefined) given.host = host;
    }
  }
  const options = given;
  const verify = options.checkServerIdentity ?? checkServerIdentity;
  if (typeof verify !== "function") throw invalidArgType("options.checkServerIdentity", "Function", verify);
  if (options.servername && net.isIP(options.servername)) {
    throw invalidArgValue("options.servername", options.servername, "Setting the TLS ServerName to an IP address is not permitted.");
  }
  const rejectUnauthorized = options.rejectUnauthorized !== false;
  const context = options.secureContext ?? createSecureContext(options);
  const tlssock = new TLSSocket(options.socket, {
    allowHalfOpen: options.allowHalfOpen,
    secureContext: context,
    isServer: false,
    requestCert: true,
    rejectUnauthorized,
    ALPNProtocols: options.ALPNProtocols,
    highWaterMark: options.highWaterMark,
    signal: options.signal,
    noDelay: options.noDelay,
    keepAlive: options.keepAlive,
    keepAliveInitialDelay: options.keepAliveInitialDelay,
  });
  if (cb) tlssock.once("secureConnect", cb);
  if (options.session) tlssock.setSession(options.session);
  if (options.servername) tlssock.setServername(options.servername);
  if (!options.socket) {
    if (options.timeout) tlssock.setTimeout(options.timeout);
    const connectOpts: NetConnectOpts = {
      port: options.port,
      host: options.host,
      path: options.path,
      localAddress: options.localAddress,
      localPort: options.localPort,
      family: options.family,
      lookup: options.lookup,
    };
    tlssock.connect(connectOpts, () => tlssock._start());
  }
  tlssock._releaseControl();
  if (options.socket) tlssock._start();
  const onConnectEnd = (): void => {
    if (!tlssock._hadError) {
      tlssock._hadError = true;
      const error = connResetException("Client network socket disconnected before secure TLS connection was established");
      tlssock.destroy(error);
    }
  };
  tlssock.on("secure", () => {
    let verifyError: Error | null | undefined = tlssock._verifyError();
    if (!verifyError && !tlssock.isSessionReused()) {
      verifyError = verify(sessionServerIdentity(options), tlssock.getPeerCertificate(true));
    }
    if (verifyError) {
      tlssock.authorized = false;
      tlssock.authorizationError = (verifyError as NodeJS.ErrnoException).code || verifyError.message;
      if (rejectUnauthorized) {
        tlssock.destroy(verifyError);
        return;
      }
    } else {
      tlssock.authorized = true;
    }
    tlssock.secureConnecting = false;
    tlssock.emit("secureConnect");
    tlssock._verified = true;
    const session = tlssock._pendingSession;
    tlssock._pendingSession = null;
    if (session) tlssock.emit("session", session);
    tlssock.removeListener("end", onConnectEnd);
  });
  tlssock.prependListener("end", onConnectEnd);
  return tlssock;
}

export function convertALPNProtocols(protocols: string[] | Uint8Array, out: { ALPNProtocols?: Buffer | undefined }): void {
  const names = alpnOf(protocols).split(",");
  const parts: number[] = [];
  for (const n of names) {
    if (!n) continue;
    const b = Buffer.from(n, "latin1");
    parts.push(b.length);
    for (const byte of b) parts.push(byte);
  }
  out.ALPNProtocols = Buffer.from(parts);
}
