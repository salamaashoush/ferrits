// `node:crypto` overlay over `ferrits:internal/crypto` (BoringSSL).
// Adds `constants`, `hkdf`/`hkdfSync`, `pbkdf2`, `randomUUIDv7`,
// `randomFill`/`randomFillSync`, `generateKey`/`generateKeySync`,
// `generateKeyPair`, `createMac`/`Mac`, `prng`/`rng`/`pseudoRandomBytes`,
// `getHashes`, `getCiphers`, `getCurves`, `getMacs`, `getCipherInfo`,
// `getFips`, `setFips`, `fips`, `secureHeapUsed`, and `webcrypto`.

import * as internal from "ferrits:internal/crypto";
import {
  NodeError,
  NodeRangeError,
  NodeTypeError,
  invalidArgType,
  invalidArgValue,
  outOfRange,
} from "./internal/errors.ts";

export const constants = {
  OPENSSL_VERSION_NUMBER: 810549376,
  SSL_OP_ALL: 2147485776,
  SSL_OP_ALLOW_NO_DHE_KEX: 1024,
  SSL_OP_ALLOW_UNSAFE_LEGACY_RENEGOTIATION: 262144,
  SSL_OP_CIPHER_SERVER_PREFERENCE: 4194304,
  SSL_OP_CISCO_ANYCONNECT: 32768,
  SSL_OP_COOKIE_EXCHANGE: 8192,
  SSL_OP_CRYPTOPRO_TLSEXT_BUG: 2147483648,
  SSL_OP_DONT_INSERT_EMPTY_FRAGMENTS: 2048,
  SSL_OP_LEGACY_SERVER_CONNECT: 4,
  SSL_OP_NO_COMPRESSION: 131072,
  SSL_OP_NO_ENCRYPT_THEN_MAC: 524288,
  SSL_OP_NO_QUERY_MTU: 4096,
  SSL_OP_NO_RENEGOTIATION: 1073741824,
  SSL_OP_NO_SESSION_RESUMPTION_ON_RENEGOTIATION: 65536,
  SSL_OP_NO_SSLv2: 0,
  SSL_OP_NO_SSLv3: 33554432,
  SSL_OP_NO_TICKET: 16384,
  SSL_OP_NO_TLSv1: 67108864,
  SSL_OP_NO_TLSv1_1: 268435456,
  SSL_OP_NO_TLSv1_2: 134217728,
  SSL_OP_NO_TLSv1_3: 536870912,
  SSL_OP_PRIORITIZE_CHACHA: 2097152,
  SSL_OP_TLS_ROLLBACK_BUG: 8388608,
  ENGINE_METHOD_RSA: 1,
  ENGINE_METHOD_DSA: 2,
  ENGINE_METHOD_DH: 4,
  ENGINE_METHOD_RAND: 8,
  ENGINE_METHOD_EC: 2048,
  ENGINE_METHOD_CIPHERS: 64,
  ENGINE_METHOD_DIGESTS: 128,
  ENGINE_METHOD_PKEY_METHS: 512,
  ENGINE_METHOD_PKEY_ASN1_METHS: 1024,
  ENGINE_METHOD_ALL: 65535,
  ENGINE_METHOD_NONE: 0,
  DH_CHECK_P_NOT_SAFE_PRIME: 2,
  DH_CHECK_P_NOT_PRIME: 1,
  DH_UNABLE_TO_CHECK_GENERATOR: 4,
  DH_NOT_SUITABLE_GENERATOR: 8,
  RSA_PKCS1_PADDING: 1,
  RSA_SSLV23_PADDING: 2,
  RSA_NO_PADDING: 3,
  RSA_PKCS1_OAEP_PADDING: 4,
  RSA_X931_PADDING: 5,
  RSA_PKCS1_PSS_PADDING: 6,
  RSA_PSS_SALTLEN_DIGEST: -1,
  RSA_PSS_SALTLEN_MAX_SIGN: -2,
  RSA_PSS_SALTLEN_AUTO: -2,
  TLS1_VERSION: 769,
  TLS1_1_VERSION: 770,
  TLS1_2_VERSION: 771,
  TLS1_3_VERSION: 772,
  POINT_CONVERSION_COMPRESSED: 2,
  POINT_CONVERSION_UNCOMPRESSED: 4,
  POINT_CONVERSION_HYBRID: 6,
  defaultCoreCipherList:
    "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-AES256-GCM-SHA384:DHE-RSA-AES128-GCM-SHA256:ECDHE-RSA-AES128-SHA256:DHE-RSA-AES128-SHA256:ECDHE-RSA-AES256-SHA384:DHE-RSA-AES256-SHA384:ECDHE-RSA-AES256-SHA256:DHE-RSA-AES256-SHA256:HIGH:!aNULL:!eNULL:!EXPORT:!DES:!RC4:!MD5:!PSK:!SRP:!CAMELLIA",
  defaultCipherList:
    "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-AES256-GCM-SHA384:DHE-RSA-AES128-GCM-SHA256:ECDHE-RSA-AES128-SHA256:DHE-RSA-AES128-SHA256:ECDHE-RSA-AES256-SHA384:DHE-RSA-AES256-SHA384:ECDHE-RSA-AES256-SHA256:DHE-RSA-AES256-SHA256:HIGH:!aNULL:!eNULL:!EXPORT:!DES:!RC4:!MD5:!PSK:!SRP:!CAMELLIA",
};

export const fips = false;

export function getFips(): number {
  return 0;
}

export function setFips(bool: boolean): void {
  if (bool) {
    throw new NodeError("ERR_CRYPTO_FIPS_UNAVAILABLE", "Cannot set FIPS mode: FIPS is not supported in this build");
  }
}

export interface SecureHeapUsage {
  total: number;
  used: number;
  utilization: number;
  min: number;
}

export function secureHeapUsed(): SecureHeapUsage {
  return { total: 0, used: 0, utilization: NaN, min: 2 };
}

export function prng(size: number): Buffer {
  return internal.randomBytes(size);
}

export function rng(size: number): Buffer {
  return internal.randomBytes(size);
}

export function pseudoRandomBytes(size: number): Buffer {
  return internal.randomBytes(size);
}

const HEX = "0123456789abcdef";

function byteHex(b: number): string {
  return HEX[(b >> 4) & 0xf]! + HEX[b & 0xf]!;
}

// RFC 9562 UUIDv7: 48-bit Unix ms timestamp + version 7 + 12-bit rand_a + variant 10 + 62-bit rand_b.
export function randomUUIDv7(): string {
  const ms = Date.now();
  const rnd = internal.randomBytes(10);
  const b = new Uint8Array(16);
  const hi = Math.floor(ms / 0x100000000);
  const lo = ms >>> 0;
  b[0] = (hi >>> 8) & 0xff;
  b[1] = hi & 0xff;
  b[2] = (lo >>> 24) & 0xff;
  b[3] = (lo >>> 16) & 0xff;
  b[4] = (lo >>> 8) & 0xff;
  b[5] = lo & 0xff;
  b[6] = (rnd[0]! & 0x0f) | 0x70;
  b[7] = rnd[1]!;
  b[8] = (rnd[2]! & 0x3f) | 0x80;
  b[9] = rnd[3]!;
  b[10] = rnd[4]!;
  b[11] = rnd[5]!;
  b[12] = rnd[6]!;
  b[13] = rnd[7]!;
  b[14] = rnd[8]!;
  b[15] = rnd[9]!;
  return (
    byteHex(b[0]!) + byteHex(b[1]!) + byteHex(b[2]!) + byteHex(b[3]!) + "-" +
    byteHex(b[4]!) + byteHex(b[5]!) + "-" +
    byteHex(b[6]!) + byteHex(b[7]!) + "-" +
    byteHex(b[8]!) + byteHex(b[9]!) + "-" +
    byteHex(b[10]!) + byteHex(b[11]!) + byteHex(b[12]!) + byteHex(b[13]!) + byteHex(b[14]!) + byteHex(b[15]!)
  );
}

export function randomFillSync<T extends Uint8Array>(buffer: T, offset?: number, size?: number): T {
  const off = offset ?? 0;
  const maxLen = buffer.byteLength - off;
  const len = size ?? maxLen;
  if (off < 0 || off > buffer.byteLength) throw outOfRange("offset", `>= 0 && <= ${buffer.byteLength}`, off);
  if (len < 0 || len > maxLen) throw outOfRange("size", `>= 0 && <= ${maxLen}`, len);
  if (len > 0) {
    const rnd = internal.randomBytes(len);
    for (let i = 0; i < len; i++) {
      buffer[off + i] = rnd[i]!;
    }
  }
  return buffer;
}

export function randomFill<T extends Uint8Array>(
  buffer: T,
  offsetOrCb: number | ((err: Error | null, buf: T) => void),
  sizeOrCb?: number | ((err: Error | null, buf: T) => void),
  callback?: (err: Error | null, buf: T) => void,
): void {
  let off = 0;
  let sz: number | undefined;
  let cb: ((err: Error | null, buf: T) => void) | undefined;
  if (typeof offsetOrCb === "function") {
    cb = offsetOrCb;
  } else {
    off = offsetOrCb;
    if (typeof sizeOrCb === "function") {
      cb = sizeOrCb;
    } else {
      sz = sizeOrCb;
      cb = callback;
    }
  }
  const done = cb;
  if (typeof done !== "function") throw invalidArgType("callback", "function", done);
  try {
    const out = randomFillSync(buffer, off, sz);
    queueMicrotask(() => done(null, out));
  } catch (err) {
    queueMicrotask(() => done(err as Error, buffer));
  }
}

export function getHashes(): string[] {
  return ["md5", "sha1", "sha224", "sha256", "sha384", "sha512"];
}

export function getCiphers(): string[] {
  return [
    "aes-128-cbc",
    "aes-128-ctr",
    "aes-128-ecb",
    "aes-128-gcm",
    "aes-192-cbc",
    "aes-192-ctr",
    "aes-192-ecb",
    "aes-192-gcm",
    "aes-256-cbc",
    "aes-256-ctr",
    "aes-256-ecb",
    "aes-256-gcm",
    "chacha20-poly1305",
  ];
}

export function getCurves(): string[] {
  return ["prime256v1", "secp384r1", "secp521r1", "X25519"];
}

export function getMacs(): string[] {
  return ["hmac", "poly1305"];
}

export interface CipherInfo {
  mode: string;
  name: string;
  nid: number;
  keyLength: number;
  blockSize?: number;
  ivLength?: number;
}

export function getCipherInfo(nameOrNid: string | number): CipherInfo | undefined {
  const key = typeof nameOrNid === "string" ? nameOrNid.toLowerCase() : nameOrNid;
  if (key === "aes-128-cbc" || key === 419) return { mode: "cbc", name: "aes-128-cbc", nid: 419, keyLength: 16, blockSize: 16, ivLength: 16 };
  if (key === "aes-192-cbc" || key === 423) return { mode: "cbc", name: "aes-192-cbc", nid: 423, keyLength: 24, blockSize: 16, ivLength: 16 };
  if (key === "aes-256-cbc" || key === 427) return { mode: "cbc", name: "aes-256-cbc", nid: 427, keyLength: 32, blockSize: 16, ivLength: 16 };
  if (key === "aes-128-ctr" || key === 904) return { mode: "ctr", name: "aes-128-ctr", nid: 904, keyLength: 16, blockSize: 1, ivLength: 16 };
  if (key === "aes-192-ctr" || key === 905) return { mode: "ctr", name: "aes-192-ctr", nid: 905, keyLength: 24, blockSize: 1, ivLength: 16 };
  if (key === "aes-256-ctr" || key === 906) return { mode: "ctr", name: "aes-256-ctr", nid: 906, keyLength: 32, blockSize: 1, ivLength: 16 };
  if (key === "aes-128-ecb" || key === 418) return { mode: "ecb", name: "aes-128-ecb", nid: 418, keyLength: 16, blockSize: 16 };
  if (key === "aes-192-ecb" || key === 422) return { mode: "ecb", name: "aes-192-ecb", nid: 422, keyLength: 24, blockSize: 16 };
  if (key === "aes-256-ecb" || key === 426) return { mode: "ecb", name: "aes-256-ecb", nid: 426, keyLength: 32, blockSize: 16 };
  if (key === "aes-128-gcm" || key === "id-aes128-gcm" || key === 895) return { mode: "gcm", name: "id-aes128-gcm", nid: 895, keyLength: 16, blockSize: 1, ivLength: 12 };
  if (key === "aes-192-gcm" || key === "id-aes192-gcm" || key === 898) return { mode: "gcm", name: "id-aes192-gcm", nid: 898, keyLength: 24, blockSize: 1, ivLength: 12 };
  if (key === "aes-256-gcm" || key === "id-aes256-gcm" || key === 901) return { mode: "gcm", name: "id-aes256-gcm", nid: 901, keyLength: 32, blockSize: 1, ivLength: 12 };
  if (key === "chacha20-poly1305" || key === 1018) return { mode: "stream", name: "chacha20-poly1305", nid: 1018, keyLength: 32, blockSize: 1, ivLength: 12 };
  return undefined;
}

function toBytes(input: string | Uint8Array | ArrayBuffer): Buffer {
  if (typeof input === "string") return Buffer.from(input, "utf8");
  if (input instanceof ArrayBuffer) return Buffer.from(new Uint8Array(input));
  return Buffer.from(input);
}

// RFC 5869 HKDF (Extract + Expand) over BoringSSL HMAC.
export function hkdfSync(
  digest: string,
  ikm: string | Uint8Array | ArrayBuffer,
  salt: string | Uint8Array | ArrayBuffer,
  info: string | Uint8Array | ArrayBuffer,
  keylen: number,
): ArrayBuffer {
  if (!Number.isInteger(keylen) || keylen < 0) {
    throw outOfRange("keylen", "a non-negative integer", keylen);
  }
  const ikmBuf = toBytes(ikm);
  const saltBuf = toBytes(salt);
  const infoBuf = toBytes(info);
  const prk = internal.createHmac(digest, saltBuf.byteLength > 0 ? saltBuf : Buffer.alloc(1)).update(ikmBuf).digest();
  const hashLen = prk.byteLength;
  const maxLen = 255 * hashLen;
  if (keylen > maxLen) {
    throw new NodeRangeError("ERR_OUT_OF_RANGE", `The value of "keylen" is out of range. It must be <= ${maxLen}. Received ${keylen}`);
  }
  const out = new Uint8Array(keylen);
  let pos = 0;
  let prev = Buffer.alloc(0);
  let counter = 1;
  while (pos < keylen) {
    const h = internal.createHmac(digest, prk);
    if (prev.byteLength > 0) h.update(prev);
    if (infoBuf.byteLength > 0) h.update(infoBuf);
    h.update(Buffer.from([counter]));
    prev = h.digest();
    const take = Math.min(prev.byteLength, keylen - pos);
    for (let i = 0; i < take; i++) out[pos + i] = prev[i]!;
    pos += take;
    counter++;
  }
  return out.buffer;
}

export function hkdf(
  digest: string,
  ikm: string | Uint8Array | ArrayBuffer,
  salt: string | Uint8Array | ArrayBuffer,
  info: string | Uint8Array | ArrayBuffer,
  keylen: number,
  callback: (err: Error | null, derivedKey: ArrayBuffer) => void,
): void {
  try {
    const derived = hkdfSync(digest, ikm, salt, info, keylen);
    queueMicrotask(() => callback(null, derived));
  } catch (err) {
    queueMicrotask(() => callback(err as Error, new ArrayBuffer(0)));
  }
}

export function pbkdf2(
  password: string,
  salt: string | Uint8Array,
  iterations: number,
  keylen: number,
  digest: string,
  callback: (err: Error | null, derivedKey: Buffer) => void,
): void {
  try {
    const saltBuf = typeof salt === "string" ? Buffer.from(salt, "utf8") : Buffer.from(salt);
    const derived = internal.pbkdf2Sync(password, saltBuf, iterations, keylen, digest);
    queueMicrotask(() => callback(null, derived));
  } catch (err) {
    queueMicrotask(() => callback(err as Error, Buffer.alloc(0)));
  }
}

export function generateKeySync(type: "hmac" | "aes", options: { length: number }): ReturnType<typeof internal.createSecretKey> {
  const bits = options.length;
  if (type === "aes" && bits !== 128 && bits !== 192 && bits !== 256) {
    throw new NodeRangeError("ERR_OUT_OF_RANGE", `AES key length must be 128, 192, or 256 bits. Received ${bits}`);
  }
  if (!Number.isInteger(bits) || bits < 8 || bits % 8 !== 0) {
    throw outOfRange("options.length", "a positive multiple of 8", bits);
  }
  return internal.createSecretKey(internal.randomBytes(bits / 8));
}

export function generateKey(
  type: "hmac" | "aes",
  options: { length: number },
  callback: (err: Error | null, key: ReturnType<typeof internal.createSecretKey>) => void,
): void {
  try {
    const key = generateKeySync(type, options);
    queueMicrotask(() => callback(null, key));
  } catch (err) {
    queueMicrotask(() => callback(err as Error, internal.createSecretKey(Buffer.alloc(0))));
  }
}

export const webcrypto = crypto;

type KeyObj = ReturnType<typeof internal.createSecretKey>;
type TextEnc = "hex" | "base64" | "base64url" | "latin1" | "utf8" | "utf-8" | "ascii" | "binary";

function asBuf(input: string | Uint8Array | ArrayBuffer, enc: TextEnc = "utf8"): Buffer {
  if (typeof input === "string") return Buffer.from(input, enc);
  if (input instanceof ArrayBuffer) return Buffer.from(new Uint8Array(input));
  return Buffer.from(input);
}

function encodeBuf(buf: Buffer, enc?: TextEnc): Buffer | string {
  if (!enc) return buf;
  return buf.toString(enc);
}

// ----------------------------------------------------------- generateKeyPair

export interface GenerateKeyPairEncoding {
  type?: string;
  format: "pem" | "der";
  cipher?: string;
  passphrase?: string | Uint8Array;
}

export interface GenerateKeyPairOptions {
  modulusLength?: number;
  publicExponent?: number;
  namedCurve?: string;
  publicKeyEncoding?: GenerateKeyPairEncoding;
  privateKeyEncoding?: GenerateKeyPairEncoding;
}

function normalizeEcCurve(curve: string): string | null {
  if (curve === "P-256" || curve === "prime256v1") return "P-256";
  if (curve === "P-384" || curve === "secp384r1") return "P-384";
  if (curve === "P-521" || curve === "secp521r1") return "P-521";
  return null;
}

function validateKeyEncoding(
  enc: GenerateKeyPairEncoding | undefined,
  propName: string,
  expectedType: string,
): "pem" | "der" | null {
  if (enc === undefined) return null;
  if (enc.cipher !== undefined || enc.passphrase !== undefined) {
    throw new NodeError("ERR_CRYPTO_INVALID_KEY_OBJECT_TYPE", `Encrypted ${propName} is not supported`);
  }
  if (enc.type !== undefined && enc.type !== expectedType) {
    throw invalidArgValue(`${propName}.type`, enc.type, `must be '${expectedType}'`);
  }
  if (enc.format !== "pem" && enc.format !== "der") {
    throw invalidArgValue(`${propName}.format`, enc.format, "must be 'pem' or 'der'");
  }
  return enc.format;
}

export function generateKeyPair(
  type: string,
  callback: (err: Error | null, publicKey: KeyObj, privateKey: KeyObj) => void,
): void;
export function generateKeyPair(
  type: string,
  options: {
    modulusLength?: number;
    publicExponent?: number;
    namedCurve?: string;
    publicKeyEncoding: { type?: string; format: "pem" };
    privateKeyEncoding: { type?: string; format: "pem" };
  },
  callback: (err: Error | null, publicKey: string, privateKey: string) => void,
): void;
export function generateKeyPair(
  type: string,
  options: {
    modulusLength?: number;
    publicExponent?: number;
    namedCurve?: string;
    publicKeyEncoding: { type?: string; format: "der" };
    privateKeyEncoding: { type?: string; format: "der" };
  },
  callback: (err: Error | null, publicKey: Buffer, privateKey: Buffer) => void,
): void;
export function generateKeyPair(
  type: string,
  options: {
    modulusLength?: number;
    publicExponent?: number;
    namedCurve?: string;
    publicKeyEncoding?: undefined;
    privateKeyEncoding?: undefined;
  } | undefined,
  callback: (err: Error | null, publicKey: KeyObj, privateKey: KeyObj) => void,
): void;
export function generateKeyPair(
  type: string,
  options: GenerateKeyPairOptions | undefined,
  callback: (err: Error | null, publicKey: any, privateKey: any) => void,
): void;
export function generateKeyPair(
  type: string,
  optionsOrCb: GenerateKeyPairOptions | undefined | ((err: Error | null, publicKey: any, privateKey: any) => void),
  callback?: (err: Error | null, publicKey: any, privateKey: any) => void,
): void {
  const opts: GenerateKeyPairOptions | undefined = typeof optionsOrCb === "function" ? undefined : optionsOrCb;
  const done = typeof optionsOrCb === "function" ? optionsOrCb : callback;
  if (typeof done !== "function") throw invalidArgType("callback", "function", done);

  let rsaBits = 0;
  let rsaExp = 65537;
  let ecCurve = "";

  if (type === "rsa") {
    if (typeof opts?.modulusLength !== "number") {
      throw invalidArgType("options.modulusLength", "number", opts?.modulusLength);
    }
    rsaBits = opts.modulusLength;
    if (opts.publicExponent !== undefined) {
      if (typeof opts.publicExponent !== "number") {
        throw invalidArgType("options.publicExponent", "number", opts.publicExponent);
      }
      rsaExp = opts.publicExponent;
    }
  } else if (type === "ec") {
    if (typeof opts?.namedCurve !== "string") {
      throw invalidArgType("options.namedCurve", "string", opts?.namedCurve);
    }
    const normalized = normalizeEcCurve(opts.namedCurve);
    if (normalized === null) {
      throw new NodeError("ERR_CRYPTO_INVALID_CURVE", "Invalid EC curve name");
    }
    ecCurve = normalized;
  } else if (
    type !== "ed25519" &&
    type !== "x25519" &&
    type !== "ml-kem-768" &&
    type !== "ml-kem-1024"
  ) {
    throw invalidArgValue("type", type, "must be a supported key type");
  }

  const pubFmt = validateKeyEncoding(opts?.publicKeyEncoding, "options.publicKeyEncoding", "spki");
  const privFmt = validateKeyEncoding(opts?.privateKeyEncoding, "options.privateKeyEncoding", "pkcs8");

  queueMicrotask(() => {
    try {
      const pair =
        type === "rsa"
          ? internal._genKeyPairRsa(rsaBits, rsaExp)
          : type === "ec"
            ? internal._genKeyPairEc(ecCurve)
            : type === "ed25519"
              ? internal._genKeyPairEd25519()
              : type === "x25519"
                ? internal._genKeyPairX25519()
                : type === "ml-kem-768"
                  ? internal._genKeyPairMlKem(768)
                  : internal._genKeyPairMlKem(1024);
      let pubOut: any = pair.publicKey;
      if (pubFmt === "pem") pubOut = pair.publicKey.export({ format: "pem" });
      else if (pubFmt === "der") pubOut = pair.publicKey.export({ format: "der" });
      let privOut: any = pair.privateKey;
      if (privFmt === "pem") privOut = pair.privateKey.export({ format: "pem" });
      else if (privFmt === "der") privOut = pair.privateKey.export({ format: "der" });
      done(null, pubOut, privOut);
    } catch (err) {
      const errPub: any =
        pubFmt === "pem" ? "" : pubFmt === "der" ? Buffer.alloc(0) : internal.createSecretKey(Buffer.alloc(0));
      const errPriv: any =
        privFmt === "pem" ? "" : privFmt === "der" ? Buffer.alloc(0) : internal.createSecretKey(Buffer.alloc(0));
      done(err as Error, errPub, errPriv);
    }
  });
}

// ----------------------------------------------------------------- createMac

export interface MacOptions {
  digest?: string;
}

function readLeBigInt(buf: Uint8Array, offset: number, len: number): bigint {
  let n = 0n;
  for (let i = len - 1; i >= 0; i--) {
    n = (n << 8n) | BigInt(buf[offset + i]!);
  }
  return n;
}

function poly1305Compute(key: Uint8Array, msg: Uint8Array): Buffer {
  const p = (1n << 130n) - 5n;
  const mask128 = (1n << 128n) - 1n;
  const rBytes = new Uint8Array(16);
  for (let i = 0; i < 16; i++) rBytes[i] = key[i]!;
  rBytes[3] = rBytes[3]! & 15;
  rBytes[7] = rBytes[7]! & 15;
  rBytes[11] = rBytes[11]! & 15;
  rBytes[15] = rBytes[15]! & 15;
  rBytes[4] = rBytes[4]! & 252;
  rBytes[8] = rBytes[8]! & 252;
  rBytes[12] = rBytes[12]! & 252;
  const r = readLeBigInt(rBytes, 0, 16);
  const s = readLeBigInt(key, 16, 16);
  let acc = 0n;
  for (let off = 0; off < msg.length; off += 16) {
    const take = Math.min(16, msg.length - off);
    const n = readLeBigInt(msg, off, take) | (1n << BigInt(take * 8));
    acc = ((acc + n) * r) % p;
  }
  let tag = (acc + s) & mask128;
  const out = Buffer.alloc(16);
  for (let i = 0; i < 16; i++) {
    out[i] = Number(tag & 0xffn);
    tag >>= 8n;
  }
  return out;
}

function macKeyToBuf(key: Uint8Array | ArrayBuffer | ArrayBufferView): Buffer {
  if (key instanceof Uint8Array) return Buffer.from(key);
  if (key instanceof ArrayBuffer) return Buffer.from(new Uint8Array(key));
  if (ArrayBuffer.isView(key)) {
    return Buffer.from(key.buffer as ArrayBuffer, key.byteOffset, key.byteLength);
  }
  throw invalidArgType("key", ["ArrayBuffer", "Buffer", "TypedArray", "DataView", "KeyObject"], key);
}

export class Mac {
  private readonly _kind: "hmac" | "poly1305";
  private readonly _digest: string;
  private readonly _key: Buffer;
  private readonly _chunks: Buffer[] = [];
  private _finalized = false;

  constructor(algorithm: string, key: Uint8Array | ArrayBuffer | ArrayBufferView, options?: MacOptions) {
    const keyBuf = macKeyToBuf(key);
    const lower = algorithm.toLowerCase();
    if (lower === "hmac") {
      const digest = options?.digest;
      if (typeof digest !== "string" || digest.length === 0) {
        throw new NodeTypeError("ERR_CRYPTO_INVALID_MAC", `Invalid MAC: ${algorithm}`);
      }
      // Validate digest eagerly so an unknown digest fails at createMac().
      internal.createHmac(digest, keyBuf);
      this._kind = "hmac";
      this._digest = digest;
      this._key = keyBuf;
    } else if (lower === "poly1305") {
      if (keyBuf.byteLength !== 32) {
        throw new NodeTypeError("ERR_CRYPTO_INVALID_MAC", `Invalid MAC: ${algorithm}`);
      }
      this._kind = "poly1305";
      this._digest = "";
      this._key = keyBuf;
    } else {
      throw new NodeTypeError("ERR_CRYPTO_INVALID_MAC", `Invalid MAC: ${algorithm}`);
    }
  }

  update(data: string | Uint8Array | ArrayBuffer, inputEncoding?: TextEnc): this {
    if (this._finalized) {
      throw new NodeError("ERR_CRYPTO_MAC_FINALIZED", "MAC already finalized");
    }
    this._chunks.push(asBuf(data, inputEncoding ?? "utf8"));
    return this;
  }

  final(): Buffer;
  final(outputEncoding: TextEnc): string;
  final(outputEncoding?: TextEnc): Buffer | string {
    if (this._finalized) {
      throw new NodeError("ERR_CRYPTO_MAC_FINALIZED", "MAC already finalized");
    }
    this._finalized = true;
    const data = this._chunks.length === 0 ? Buffer.alloc(0) : Buffer.concat(this._chunks);
    const out =
      this._kind === "hmac"
        ? internal.createHmac(this._digest, this._key).update(data).digest()
        : poly1305Compute(this._key, data);
    return encodeBuf(out, outputEncoding);
  }
}

export function createMac(
  algorithm: string,
  key: Uint8Array | ArrayBuffer | ArrayBufferView,
  options?: MacOptions,
): Mac {
  return new Mac(algorithm, key, options);
}

// ------------------------------------------------------------------- scrypt

export interface ScryptOptions {
  cost?: number;
  N?: number;
  blockSize?: number;
  r?: number;
  parallelization?: number;
  p?: number;
  maxmem?: number;
}

export function scryptSync(
  password: string | Uint8Array | ArrayBuffer,
  salt: string | Uint8Array | ArrayBuffer,
  keylen: number,
  options?: ScryptOptions,
): Buffer {
  const N = options?.cost ?? options?.N ?? 16384;
  const r = options?.blockSize ?? options?.r ?? 8;
  const p = options?.parallelization ?? options?.p ?? 1;
  const maxmem = options?.maxmem ?? 32 * 1024 * 1024;
  return internal._scrypt(toBytes(password), toBytes(salt), keylen, N, r, p, maxmem);
}

export function scrypt(
  password: string | Uint8Array | ArrayBuffer,
  salt: string | Uint8Array | ArrayBuffer,
  keylen: number,
  optionsOrCb: ScryptOptions | ((err: Error | null, derivedKey: Buffer) => void),
  callback?: (err: Error | null, derivedKey: Buffer) => void,
): void {
  const opts = typeof optionsOrCb === "function" ? undefined : optionsOrCb;
  const done = typeof optionsOrCb === "function" ? optionsOrCb : callback;
  if (typeof done !== "function") throw invalidArgType("callback", "function", done);
  try {
    const derived = scryptSync(password, salt, keylen, opts);
    queueMicrotask(() => done(null, derived));
  } catch (err) {
    queueMicrotask(() => done(err as Error, Buffer.alloc(0)));
  }
}

// ---------------------------------------------------------- Sign / Verify

function toPrivateKeyObj(key: KeyObj | string | Uint8Array): KeyObj {
  if (typeof key === "string") return internal.createPrivateKey(key);
  if (key instanceof Uint8Array) return internal.createPrivateKey(key);
  return key;
}

function toPublicKeyObj(key: KeyObj | string | Uint8Array): KeyObj {
  if (typeof key === "string") return internal.createPublicKey(key);
  if (key instanceof Uint8Array) return internal.createPublicKey(key);
  return key;
}

export function sign(
  algorithm: string | null | undefined,
  data: string | Uint8Array | ArrayBuffer,
  key: KeyObj | string | Uint8Array,
): Buffer {
  return internal._signKey(algorithm ?? "", toBytes(data), toPrivateKeyObj(key));
}

export function verify(
  algorithm: string | null | undefined,
  data: string | Uint8Array | ArrayBuffer,
  key: KeyObj | string | Uint8Array,
  signature: Uint8Array | ArrayBuffer,
): boolean {
  return internal._verifyKey(algorithm ?? "", toBytes(data), toPublicKeyObj(key), toBytes(signature));
}

export class Sign {
  private readonly _alg: string;
  private readonly _chunks: Buffer[] = [];

  constructor(algorithm: string) {
    this._alg = algorithm;
  }

  update(data: string | Uint8Array | ArrayBuffer, inputEncoding?: TextEnc): this {
    this._chunks.push(asBuf(data, inputEncoding ?? "utf8"));
    return this;
  }

  sign(privateKey: KeyObj | string | Uint8Array): Buffer;
  sign(privateKey: KeyObj | string | Uint8Array, outputEncoding: TextEnc): string;
  sign(privateKey: KeyObj | string | Uint8Array, outputEncoding?: TextEnc): Buffer | string {
    const joined = Buffer.concat(this._chunks);
    const sig = internal._signKey(this._alg, joined, toPrivateKeyObj(privateKey));
    return encodeBuf(sig, outputEncoding);
  }
}

export function createSign(algorithm: string): Sign {
  return new Sign(algorithm);
}

export class Verify {
  private readonly _alg: string;
  private readonly _chunks: Buffer[] = [];

  constructor(algorithm: string) {
    this._alg = algorithm;
  }

  update(data: string | Uint8Array | ArrayBuffer, inputEncoding?: TextEnc): this {
    this._chunks.push(asBuf(data, inputEncoding ?? "utf8"));
    return this;
  }

  verify(
    publicKey: KeyObj | string | Uint8Array,
    signature: string | Uint8Array | ArrayBuffer,
    signatureEncoding?: TextEnc,
  ): boolean {
    const joined = Buffer.concat(this._chunks);
    const sigBuf = asBuf(signature, signatureEncoding ?? "utf8");
    return internal._verifyKey(this._alg, joined, toPublicKeyObj(publicKey), sigBuf);
  }
}

export function createVerify(algorithm: string): Verify {
  return new Verify(algorithm);
}

// ------------------------------------------------------------ diffieHellman

export function diffieHellman(options: { privateKey: KeyObj; publicKey: KeyObj }): Buffer {
  return internal._diffieHellman(options.privateKey, options.publicKey);
}

// -------------------------------------------------- RSA Encrypt / Decrypt

export interface RsaKeyOptions {
  key: KeyObj | string | Uint8Array;
  padding?: number;
  oaepHash?: string;
  oaepLabel?: Uint8Array | ArrayBuffer | ArrayBufferView;
  passphrase?: string;
}

export type RsaKeyInput = KeyObj | string | Uint8Array | RsaKeyOptions;

function rsaDataToBuf(data: string | Uint8Array | ArrayBuffer | ArrayBufferView): Buffer {
  if (typeof data === "string") return Buffer.from(data, "utf8");
  if (data instanceof Uint8Array) return Buffer.from(data);
  if (data instanceof ArrayBuffer) return Buffer.from(new Uint8Array(data));
  return Buffer.from(data.buffer as ArrayBuffer, data.byteOffset, data.byteLength);
}

function rsaLabelToBuf(label: Uint8Array | ArrayBuffer | ArrayBufferView | undefined): Buffer {
  if (label === undefined) return Buffer.alloc(0);
  if (label instanceof Uint8Array) return Buffer.from(label);
  if (label instanceof ArrayBuffer) return Buffer.from(new Uint8Array(label));
  return Buffer.from(label.buffer as ArrayBuffer, label.byteOffset, label.byteLength);
}

function rsaCrypt(
  keyOrOpts: RsaKeyInput,
  buffer: string | Uint8Array | ArrayBuffer | ArrayBufferView,
  op: number,
  defaultPadding: number,
  requirePrivate: boolean,
): Buffer {
  let keyObj: KeyObj;
  let padding = defaultPadding;
  let oaepHash = "sha1";
  let oaepLabel = Buffer.alloc(0);

  if (typeof keyOrOpts === "string") {
    keyObj = requirePrivate ? internal.createPrivateKey(keyOrOpts) : internal.createPublicKey(keyOrOpts);
  } else if (keyOrOpts instanceof Uint8Array) {
    keyObj = requirePrivate ? internal.createPrivateKey(keyOrOpts) : internal.createPublicKey(keyOrOpts);
  } else if ("key" in keyOrOpts) {
    keyObj = requirePrivate ? toPrivateKeyObj(keyOrOpts.key) : toPublicKeyObj(keyOrOpts.key);
    if (keyOrOpts.padding !== undefined) padding = keyOrOpts.padding;
    if (keyOrOpts.oaepHash !== undefined) oaepHash = keyOrOpts.oaepHash;
    if (keyOrOpts.oaepLabel !== undefined) oaepLabel = rsaLabelToBuf(keyOrOpts.oaepLabel);
  } else {
    keyObj = keyOrOpts;
  }

  return internal._rsaCrypt(keyObj, rsaDataToBuf(buffer), op, padding, oaepHash, oaepLabel);
}

export function publicEncrypt(
  key: RsaKeyInput,
  buffer: string | Uint8Array | ArrayBuffer | ArrayBufferView,
): Buffer {
  return rsaCrypt(key, buffer, 0, constants.RSA_PKCS1_OAEP_PADDING, false);
}

export function privateDecrypt(
  privateKey: RsaKeyInput,
  buffer: string | Uint8Array | ArrayBuffer | ArrayBufferView,
): Buffer {
  return rsaCrypt(privateKey, buffer, 1, constants.RSA_PKCS1_OAEP_PADDING, true);
}

export function privateEncrypt(
  privateKey: RsaKeyInput,
  buffer: string | Uint8Array | ArrayBuffer | ArrayBufferView,
): Buffer {
  return rsaCrypt(privateKey, buffer, 2, constants.RSA_PKCS1_PADDING, true);
}

export function publicDecrypt(
  key: RsaKeyInput,
  buffer: string | Uint8Array | ArrayBuffer | ArrayBufferView,
): Buffer {
  return rsaCrypt(key, buffer, 3, constants.RSA_PKCS1_PADDING, false);
}

// ------------------------------------------------------- BigInt Prime Tools

function bufToBigInt(buf: Uint8Array): bigint {
  let n = 0n;
  for (let i = 0; i < buf.length; i++) {
    n = (n << 8n) | BigInt(buf[i]!);
  }
  return n;
}

function bigIntToBuf(n: bigint, minBytes = 0): Buffer {
  if (n === 0n) return Buffer.alloc(minBytes > 0 ? minBytes : 1);
  let hex = n.toString(16);
  if (hex.length % 2 !== 0) hex = "0" + hex;
  const raw = Buffer.from(hex, "hex");
  if (raw.length >= minBytes) return raw;
  const padded = Buffer.alloc(minBytes);
  raw.copy(padded, minBytes - raw.length);
  return padded;
}

function modPow(base: bigint, exp: bigint, mod: bigint): bigint {
  if (mod === 1n) return 0n;
  let result = 1n;
  let b = ((base % mod) + mod) % mod;
  let e = exp;
  while (e > 0n) {
    if ((e & 1n) === 1n) result = (result * b) % mod;
    e >>= 1n;
    b = (b * b) % mod;
  }
  return result;
}

const SMALL_PRIMES: bigint[] = [
  2n, 3n, 5n, 7n, 11n, 13n, 17n, 19n, 23n, 29n, 31n, 37n, 41n, 43n, 47n, 53n,
  59n, 61n, 67n, 71n, 73n, 79n, 83n, 89n, 97n, 101n, 103n, 107n, 109n, 113n, 127n,
];

function isProbablePrime(n: bigint, checks = 16): boolean {
  if (n < 2n) return false;
  for (let i = 0; i < SMALL_PRIMES.length; i++) {
    const p = SMALL_PRIMES[i]!;
    if (n === p) return true;
    if (n % p === 0n) return false;
  }
  let d = n - 1n;
  let s = 0;
  while ((d & 1n) === 0n) {
    d >>= 1n;
    s++;
  }
  const bitLen = n.toString(2).length;
  const byteLen = Math.max(1, Math.ceil(bitLen / 8));
  const rounds = Math.max(8, checks);
  for (let i = 0; i < rounds; i++) {
    let a = 0n;
    if (i < SMALL_PRIMES.length && SMALL_PRIMES[i]! < n - 1n) {
      a = SMALL_PRIMES[i]!;
    } else {
      a = (bufToBigInt(internal.randomBytes(byteLen)) % (n - 3n)) + 2n;
    }
    let x = modPow(a, d, n);
    if (x === 1n || x === n - 1n) continue;
    let composite = true;
    for (let r = 1; r < s; r++) {
      x = (x * x) % n;
      if (x === n - 1n) {
        composite = false;
        break;
      }
    }
    if (composite) return false;
  }
  return true;
}

export function checkPrimeSync(
  candidate: bigint | Uint8Array | ArrayBuffer,
  options?: { checks?: number },
): boolean {
  const n = typeof candidate === "bigint" ? candidate : bufToBigInt(toBytes(candidate));
  return isProbablePrime(n, options?.checks ?? 16);
}

export function checkPrime(
  candidate: bigint | Uint8Array | ArrayBuffer,
  optionsOrCb: { checks?: number } | ((err: Error | null, result: boolean) => void),
  callback?: (err: Error | null, result: boolean) => void,
): void {
  const opts = typeof optionsOrCb === "function" ? undefined : optionsOrCb;
  const done = typeof optionsOrCb === "function" ? optionsOrCb : callback;
  if (typeof done !== "function") throw invalidArgType("callback", "function", done);
  try {
    const ok = checkPrimeSync(candidate, opts);
    queueMicrotask(() => done(null, ok));
  } catch (err) {
    queueMicrotask(() => done(err as Error, false));
  }
}

export interface GeneratePrimeOptions {
  bigint?: boolean;
  safe?: boolean;
  add?: bigint;
  rem?: bigint;
}

function randomPrimeBigInt(size: number, safe: boolean): bigint {
  if (!Number.isInteger(size) || size < 2) {
    throw outOfRange("size", "an integer >= 2", size);
  }
  const byteLen = Math.ceil(size / 8);
  const topBitMask = 1 << ((size - 1) & 7);
  const extraBits = byteLen * 8 - size;
  const clearMask = 0xff >>> extraBits;
  for (;;) {
    const buf = internal.randomBytes(byteLen);
    buf[0] = (buf[0]! & clearMask) | topBitMask;
    buf[byteLen - 1] = buf[byteLen - 1]! | 1;
    const n = bufToBigInt(buf);
    if (safe) {
      const q = (n - 1n) >> 1n;
      if (isProbablePrime(q, 8) && isProbablePrime(n, 16)) return n;
    } else if (isProbablePrime(n, 16)) {
      return n;
    }
  }
}

export function generatePrimeSync(size: number, options: { bigint: true; safe?: boolean }): bigint;
export function generatePrimeSync(size: number, options?: GeneratePrimeOptions): ArrayBuffer | bigint;
export function generatePrimeSync(size: number, options?: GeneratePrimeOptions): ArrayBuffer | bigint {
  const p = randomPrimeBigInt(size, options?.safe === true);
  if (options?.bigint) return p;
  const buf = bigIntToBuf(p, Math.ceil(size / 8));
  return buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength);
}

export function generatePrime(
  size: number,
  optionsOrCb: GeneratePrimeOptions | ((err: Error | null, prime: ArrayBuffer | bigint) => void),
  callback?: (err: Error | null, prime: ArrayBuffer | bigint) => void,
): void {
  const opts = typeof optionsOrCb === "function" ? undefined : optionsOrCb;
  const done = typeof optionsOrCb === "function" ? optionsOrCb : callback;
  if (typeof done !== "function") throw invalidArgType("callback", "function", done);
  try {
    const p = generatePrimeSync(size, opts);
    queueMicrotask(() => done(null, p));
  } catch (err) {
    queueMicrotask(() => done(err as Error, new ArrayBuffer(0)));
  }
}

// ------------------------------------------- DiffieHellman / MODP Groups

const MODP_GROUPS: Record<string, { prime: string; generator: number }> = {
  modp1: {
    prime:
      "FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74" +
      "020BBEA63B139B22514A08798E3404DDEF9519B3CD3A431B302B0A6DF25F1437" +
      "4FE1356D6D51C245E485B576625E7EC6F44C42E9A63A3620FFFFFFFFFFFFFFFF",
    generator: 2,
  },
  modp2: {
    prime:
      "FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74" +
      "020BBEA63B139B22514A08798E3404DDEF9519B3CD3A431B302B0A6DF25F1437" +
      "4FE1356D6D51C245E485B576625E7EC6F44C42E9A637ED6B0BFF5CB6F406B7ED" +
      "EE386BFB5A899FA5AE9F24117C4B1FE649286651ECE65381FFFFFFFFFFFFFFFF",
    generator: 2,
  },
  modp5: {
    prime:
      "FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74" +
      "020BBEA63B139B22514A08798E3404DDEF9519B3CD3A431B302B0A6DF25F1437" +
      "4FE1356D6D51C245E485B576625E7EC6F44C42E9A637ED6B0BFF5CB6F406B7ED" +
      "EE386BFB5A899FA5AE9F24117C4B1FE649286651ECE45B3DC2007CB8A163BF05" +
      "98DA48361C55D39A69163FA8FD24CF5F83655D23DCA3AD961C62F356208552BB" +
      "9ED529077096966D670C354E4ABC9804F1746C08CA237327FFFFFFFFFFFFFFFF",
    generator: 2,
  },
  modp14: {
    prime:
      "FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74" +
      "020BBEA63B139B22514A08798E3404DDEF9519B3CD3A431B302B0A6DF25F1437" +
      "4FE1356D6D51C245E485B576625E7EC6F44C42E9A637ED6B0BFF5CB6F406B7ED" +
      "EE386BFB5A899FA5AE9F24117C4B1FE649286651ECE45B3DC2007CB8A163BF05" +
      "98DA48361C55D39A69163FA8FD24CF5F83655D23DCA3AD961C62F356208552BB" +
      "9ED529077096966D670C354E4ABC9804F1746C08CA18217C32905E462E36CE3B" +
      "E39E772C180E86039B2783A2EC07A28FB5C55DF06F4C52C9DE2BCBF695581718" +
      "3995497CEA956AE515D2261898FA051015728E5A8AACAA68FFFFFFFFFFFFFFFF",
    generator: 2,
  },
};

export class DiffieHellman {
  private readonly _prime: bigint;
  private readonly _primeBytes: number;
  private readonly _generator: bigint;
  private _privateKey: bigint | null = null;
  private _publicKey: bigint | null = null;
  readonly verifyError = 0;

  constructor(
    primeOrLength: number | string | Uint8Array | ArrayBuffer,
    primeEncodingOrGenerator?: TextEnc | number | Uint8Array | ArrayBuffer,
    generator?: number | string | Uint8Array | ArrayBuffer,
    generatorEncoding?: TextEnc,
  ) {
    if (typeof primeOrLength === "number") {
      this._prime = randomPrimeBigInt(primeOrLength, false);
      this._primeBytes = Math.ceil(primeOrLength / 8);
      if (typeof primeEncodingOrGenerator === "number") {
        this._generator = BigInt(primeEncodingOrGenerator);
      } else {
        this._generator = 2n;
      }
    } else {
      const pEnc: TextEnc = typeof primeEncodingOrGenerator === "string" ? primeEncodingOrGenerator : "utf8";
      const pBuf = asBuf(primeOrLength, pEnc);
      this._prime = bufToBigInt(pBuf);
      this._primeBytes = pBuf.length;
      if (generator === undefined) {
        this._generator = typeof primeEncodingOrGenerator === "number" ? BigInt(primeEncodingOrGenerator) : 2n;
      } else if (typeof generator === "number") {
        this._generator = BigInt(generator);
      } else {
        this._generator = bufToBigInt(asBuf(generator, generatorEncoding ?? "utf8"));
      }
    }
  }

  generateKeys(): Buffer;
  generateKeys(encoding: TextEnc): string;
  generateKeys(encoding?: TextEnc): Buffer | string {
    const rnd = internal.randomBytes(this._primeBytes);
    let priv = bufToBigInt(rnd) % (this._prime - 2n);
    if (priv < 2n) priv = 2n;
    this._privateKey = priv;
    this._publicKey = modPow(this._generator, priv, this._prime);
    return encodeBuf(bigIntToBuf(this._publicKey, this._primeBytes), encoding);
  }

  computeSecret(otherPublicKey: string | Uint8Array | ArrayBuffer, inputEncoding?: TextEnc): Buffer;
  computeSecret(otherPublicKey: string | Uint8Array | ArrayBuffer, inputEncoding: TextEnc | null | undefined, outputEncoding: TextEnc): string;
  computeSecret(
    otherPublicKey: string | Uint8Array | ArrayBuffer,
    inputEncoding?: TextEnc | null,
    outputEncoding?: TextEnc,
  ): Buffer | string {
    if (this._privateKey === null) throw new Error("No private key set");
    const other = bufToBigInt(asBuf(otherPublicKey, inputEncoding ?? "utf8"));
    const secret = modPow(other, this._privateKey, this._prime);
    return encodeBuf(bigIntToBuf(secret, this._primeBytes), outputEncoding);
  }

  getPrime(): Buffer;
  getPrime(encoding: TextEnc): string;
  getPrime(encoding?: TextEnc): Buffer | string {
    return encodeBuf(bigIntToBuf(this._prime, this._primeBytes), encoding);
  }

  getGenerator(): Buffer;
  getGenerator(encoding: TextEnc): string;
  getGenerator(encoding?: TextEnc): Buffer | string {
    return encodeBuf(bigIntToBuf(this._generator, 1), encoding);
  }

  getPublicKey(): Buffer;
  getPublicKey(encoding: TextEnc): string;
  getPublicKey(encoding?: TextEnc): Buffer | string {
    if (this._publicKey === null) throw new Error("No public key set");
    return encodeBuf(bigIntToBuf(this._publicKey, this._primeBytes), encoding);
  }

  getPrivateKey(): Buffer;
  getPrivateKey(encoding: TextEnc): string;
  getPrivateKey(encoding?: TextEnc): Buffer | string {
    if (this._privateKey === null) throw new Error("No private key set");
    return encodeBuf(bigIntToBuf(this._privateKey, this._primeBytes), encoding);
  }

  setPublicKey(publicKey: string | Uint8Array | ArrayBuffer, encoding?: TextEnc): void {
    this._publicKey = bufToBigInt(asBuf(publicKey, encoding ?? "utf8"));
  }

  setPrivateKey(privateKey: string | Uint8Array | ArrayBuffer, encoding?: TextEnc): void {
    this._privateKey = bufToBigInt(asBuf(privateKey, encoding ?? "utf8"));
    this._publicKey = modPow(this._generator, this._privateKey, this._prime);
  }
}

export function createDiffieHellman(
  primeOrLength: number | string | Uint8Array | ArrayBuffer,
  primeEncodingOrGenerator?: TextEnc | number | Uint8Array | ArrayBuffer,
  generator?: number | string | Uint8Array | ArrayBuffer,
  generatorEncoding?: TextEnc,
): DiffieHellman {
  return new DiffieHellman(primeOrLength, primeEncodingOrGenerator, generator, generatorEncoding);
}

export class DiffieHellmanGroup extends DiffieHellman {
  constructor(name: string) {
    const grp = MODP_GROUPS[name];
    if (!grp) throw new Error(`Unknown Diffie-Hellman group: ${name}`);
    super(Buffer.from(grp.prime, "hex"), undefined, grp.generator);
  }
}

export function createDiffieHellmanGroup(name: string): DiffieHellmanGroup {
  return new DiffieHellmanGroup(name);
}

export function getDiffieHellman(name: string): DiffieHellmanGroup {
  return new DiffieHellmanGroup(name);
}

// --------------------------------------------------------------------- ECDH

function ecFormCode(format?: "compressed" | "uncompressed" | "hybrid"): number {
  if (format === "compressed") return 1;
  if (format === "hybrid") return 2;
  return 0;
}

export class ECDH {
  private readonly _curve: string;
  private _priv: Buffer | null = null;
  private _pub: Buffer | null = null;

  constructor(curveName: string) {
    this._curve = curveName;
  }

  static convertKey(
    key: string | Uint8Array | ArrayBuffer,
    curve: string,
    inputEncoding?: TextEnc,
    outputEncoding?: TextEnc,
    format?: "compressed" | "uncompressed" | "hybrid",
  ): Buffer | string {
    const out = internal._ecdhConvert(asBuf(key, inputEncoding ?? "utf8"), curve, ecFormCode(format));
    return encodeBuf(out, outputEncoding);
  }

  generateKeys(): Buffer;
  generateKeys(encoding: TextEnc, format?: "compressed" | "uncompressed" | "hybrid"): string;
  generateKeys(encoding?: TextEnc, format?: "compressed" | "uncompressed" | "hybrid"): Buffer | string {
    const priv = internal._ecdhGenPriv(this._curve);
    const pub = internal._ecdhPubFromPriv(this._curve, priv, ecFormCode(format));
    this._priv = priv;
    this._pub = pub;
    return encodeBuf(pub, encoding);
  }

  computeSecret(otherPublicKey: string | Uint8Array | ArrayBuffer, inputEncoding?: TextEnc): Buffer;
  computeSecret(otherPublicKey: string | Uint8Array | ArrayBuffer, inputEncoding: TextEnc | null | undefined, outputEncoding: TextEnc): string;
  computeSecret(
    otherPublicKey: string | Uint8Array | ArrayBuffer,
    inputEncoding?: TextEnc | null,
    outputEncoding?: TextEnc,
  ): Buffer | string {
    if (!this._priv) throw new Error("ECDH private key is not set");
    const secret = internal._ecdhCompute(this._curve, this._priv, asBuf(otherPublicKey, inputEncoding ?? "utf8"));
    return encodeBuf(secret, outputEncoding);
  }

  getPrivateKey(): Buffer;
  getPrivateKey(encoding: TextEnc): string;
  getPrivateKey(encoding?: TextEnc): Buffer | string {
    if (!this._priv) throw new Error("ECDH private key is not set");
    return encodeBuf(Buffer.from(this._priv), encoding);
  }

  getPublicKey(): Buffer;
  getPublicKey(encoding: TextEnc, format?: "compressed" | "uncompressed" | "hybrid"): string;
  getPublicKey(encoding?: TextEnc, format?: "compressed" | "uncompressed" | "hybrid"): Buffer | string {
    if (!this._priv && !this._pub) throw new Error("ECDH public key is not set");
    const out = this._priv
      ? internal._ecdhPubFromPriv(this._curve, this._priv, ecFormCode(format))
      : Buffer.from(this._pub!);
    return encodeBuf(out, encoding);
  }

  setPrivateKey(privateKey: string | Uint8Array | ArrayBuffer, encoding?: TextEnc): void {
    const priv = asBuf(privateKey, encoding ?? "utf8");
    this._priv = priv;
    this._pub = internal._ecdhPubFromPriv(this._curve, priv, 0);
  }

  setPublicKey(publicKey: string | Uint8Array | ArrayBuffer, encoding?: TextEnc): void {
    this._pub = asBuf(publicKey, encoding ?? "utf8");
  }
}

export function createECDH(curveName: string): ECDH {
  return new ECDH(curveName);
}

// --------------------------------------------------------- ASN.1 DER helpers

interface DerNode {
  tag: number;
  start: number;
  contentStart: number;
  end: number;
}

function derReadNode(buf: Buffer, offset: number): DerNode {
  if (offset >= buf.length) throw new Error("DER: unexpected end of input");
  const tag = buf[offset]!;
  let pos = offset + 1;
  if (pos >= buf.length) throw new Error("DER: truncated length");
  let len = buf[pos++]!;
  if ((len & 0x80) !== 0) {
    const count = len & 0x7f;
    len = 0;
    for (let i = 0; i < count; i++) {
      if (pos >= buf.length) throw new Error("DER: truncated length bytes");
      len = len * 256 + buf[pos++]!;
    }
  }
  const end = pos + len;
  if (end > buf.length) throw new Error("DER: length out of bounds");
  return { tag, start: offset, contentStart: pos, end };
}

function derChildren(buf: Buffer, node: DerNode): DerNode[] {
  const out: DerNode[] = [];
  let pos = node.contentStart;
  while (pos < node.end) {
    const child = derReadNode(buf, pos);
    out.push(child);
    pos = child.end;
  }
  return out;
}

function derDecodeOid(buf: Buffer, node: DerNode): string {
  if (node.contentStart >= node.end) return "";
  const first = buf[node.contentStart]!;
  const parts: number[] = [Math.floor(first / 40), first % 40];
  let pos = node.contentStart + 1;
  while (pos < node.end) {
    let val = 0;
    while (pos < node.end) {
      const b = buf[pos++]!;
      val = val * 128 + (b & 0x7f);
      if ((b & 0x80) === 0) break;
    }
    parts.push(val);
  }
  return parts.join(".");
}

function derDecodeString(buf: Buffer, node: DerNode): string {
  const slice = buf.subarray(node.contentStart, node.end);
  if (node.tag === 0x1e) {
    // BMPString (UTF-16BE)
    let out = "";
    for (let i = 0; i + 1 < slice.length; i += 2) {
      out += String.fromCharCode((slice[i]! << 8) | slice[i + 1]!);
    }
    return out;
  }
  return slice.toString("utf8");
}

export interface X509NameRdnAttribute {
  oid: string;
  value: string;
}

export interface X509Name {
  raw: Buffer;
  rdns: X509NameRdnAttribute[][];
}

export interface X509Extension {
  oid: string;
  critical: boolean;
  value: Buffer;
}

export interface X509Signature {
  algorithm: {
    oid: string;
    parameters?: Buffer;
  };
  value: Buffer;
}

function derParseName(buf: Buffer, node: DerNode): X509Name {
  const raw = Buffer.from(buf.subarray(node.start, node.end));
  const rdns: X509NameRdnAttribute[][] = [];
  const sets = derChildren(buf, node);
  for (let i = 0; i < sets.length; i++) {
    const setNode = sets[i]!;
    const attrs: X509NameRdnAttribute[] = [];
    const seqs = derChildren(buf, setNode);
    for (let j = 0; j < seqs.length; j++) {
      const pair = derChildren(buf, seqs[j]!);
      if (pair.length >= 2) {
        attrs.push({
          oid: derDecodeOid(buf, pair[0]!),
          value: derDecodeString(buf, pair[1]!),
        });
      }
    }
    rdns.push(attrs);
  }
  return { raw, rdns };
}

function derParseAlgId(buf: Buffer, node: DerNode): { oid: string; parameters?: Buffer } {
  const kids = derChildren(buf, node);
  const oid = kids.length > 0 ? derDecodeOid(buf, kids[0]!) : "";
  if (kids.length > 1) {
    const p = kids[1]!;
    return { oid, parameters: Buffer.from(buf.subarray(p.start, p.end)) };
  }
  return { oid };
}

interface ParsedX509Der {
  version: number;
  tbs: Buffer;
  issuerName: X509Name;
  subjectName: X509Name;
  extensions: X509Extension[];
  signature: X509Signature;
}

function parseX509Der(raw: Buffer): ParsedX509Der {
  const emptyName: X509Name = { raw: Buffer.alloc(0), rdns: [] };
  const fallback: ParsedX509Der = {
    version: 1,
    tbs: Buffer.alloc(0),
    issuerName: emptyName,
    subjectName: emptyName,
    extensions: [],
    signature: { algorithm: { oid: "" }, value: Buffer.alloc(0) },
  };
  try {
    const cert = derReadNode(raw, 0);
    const top = derChildren(raw, cert);
    if (top.length < 3) return fallback;
    const tbsNode = top[0]!;
    const algNode = top[1]!;
    const sigNode = top[2]!;
    const tbs = Buffer.from(raw.subarray(tbsNode.start, tbsNode.end));
    const sigAlgorithm = derParseAlgId(raw, algNode);
    const sigStart = sigNode.contentStart < sigNode.end ? sigNode.contentStart + 1 : sigNode.contentStart;
    const sigValue = Buffer.from(raw.subarray(sigStart, sigNode.end));

    const tbsKids = derChildren(raw, tbsNode);
    let idx = 0;
    let version = 1;
    if (tbsKids.length > 0 && tbsKids[0]!.tag === 0xa0) {
      const vKids = derChildren(raw, tbsKids[0]!);
      if (vKids.length > 0 && vKids[0]!.contentStart < vKids[0]!.end) {
        version = raw[vKids[0]!.contentStart]! + 1;
      }
      idx = 1;
    }
    // TBS sequence: [version], serialNumber, signature, issuer, validity, subject, spki, ...
    const issuerName = idx + 2 < tbsKids.length ? derParseName(raw, tbsKids[idx + 2]!) : emptyName;
    const subjectName = idx + 4 < tbsKids.length ? derParseName(raw, tbsKids[idx + 4]!) : emptyName;
    const extensions: X509Extension[] = [];
    for (let i = idx + 6; i < tbsKids.length; i++) {
      const k = tbsKids[i]!;
      if (k.tag === 0xa3) {
        const extSeqs = derChildren(raw, k);
        if (extSeqs.length > 0) {
          const extList = derChildren(raw, extSeqs[0]!);
          for (let j = 0; j < extList.length; j++) {
            const fields = derChildren(raw, extList[j]!);
            if (fields.length >= 2) {
              const oid = derDecodeOid(raw, fields[0]!);
              let critical = false;
              let valNode = fields[1]!;
              if (fields.length >= 3 && fields[1]!.tag === 0x01) {
                critical = raw[fields[1]!.contentStart]! !== 0;
                valNode = fields[2]!;
              }
              extensions.push({
                oid,
                critical,
                value: Buffer.from(raw.subarray(valNode.contentStart, valNode.end)),
              });
            }
          }
        }
      }
    }
    return {
      version,
      tbs,
      issuerName,
      subjectName,
      extensions,
      signature: { algorithm: sigAlgorithm, value: sigValue },
    };
  } catch {
    return fallback;
  }
}

// --------------------------------------------------------- Certificate (SPKAC)

const SPKAC_OID_TO_ALG: Record<string, string> = {
  "1.2.840.113549.1.1.4": "md5",
  "1.2.840.113549.1.1.5": "sha1",
  "1.2.840.113549.1.1.11": "sha256",
  "1.2.840.113549.1.1.12": "sha384",
  "1.2.840.113549.1.1.13": "sha512",
  "1.2.840.10045.4.3.2": "sha256",
  "1.2.840.10045.4.3.3": "sha384",
  "1.2.840.10045.4.3.4": "sha512",
};

function decodeSpkacBytes(spkac: string | ArrayBuffer | ArrayBufferView, encoding?: TextEnc): Buffer {
  if (typeof spkac === "string") {
    return Buffer.from(spkac, (encoding ?? "base64") as BufferEncoding);
  }
  const raw = macKeyToBuf(spkac);
  // If ASCII base64-encoded SPKAC in a Buffer (does not start with 0x30 SEQUENCE tag), decode base64.
  if (raw.length > 0 && raw[0] !== 0x30) {
    return Buffer.from(raw.toString("ascii").replace(/\s+/g, ""), "base64");
  }
  return raw;
}

function wrapPublicKeyPem(spkiDer: Buffer): Buffer {
  const b64 = spkiDer.toString("base64");
  const lines: string[] = ["-----BEGIN PUBLIC KEY-----"];
  for (let i = 0; i < b64.length; i += 64) {
    lines.push(b64.slice(i, i + 64));
  }
  lines.push("-----END PUBLIC KEY-----\n");
  return Buffer.from(lines.join("\n"), "utf8");
}

export class Certificate {
  static exportChallenge(spkac: string | ArrayBuffer | ArrayBufferView, encoding?: TextEnc): Buffer {
    try {
      const der = decodeSpkacBytes(spkac, encoding);
      const root = derReadNode(der, 0);
      const top = derChildren(der, root);
      if (top.length < 1) return Buffer.alloc(0);
      const pkac = derChildren(der, top[0]!);
      if (pkac.length < 2) return Buffer.alloc(0);
      const challengeNode = pkac[1]!;
      return Buffer.from(der.subarray(challengeNode.contentStart, challengeNode.end));
    } catch {
      return Buffer.alloc(0);
    }
  }

  static exportPublicKey(spkac: string | ArrayBuffer | ArrayBufferView, encoding?: TextEnc): Buffer {
    try {
      const der = decodeSpkacBytes(spkac, encoding);
      const root = derReadNode(der, 0);
      const top = derChildren(der, root);
      if (top.length < 1) return Buffer.alloc(0);
      const pkac = derChildren(der, top[0]!);
      if (pkac.length < 1) return Buffer.alloc(0);
      const spki = pkac[0]!;
      return wrapPublicKeyPem(Buffer.from(der.subarray(spki.start, spki.end)));
    } catch {
      return Buffer.alloc(0);
    }
  }

  static verifySpkac(spkac: string | ArrayBuffer | ArrayBufferView, encoding?: TextEnc): boolean {
    try {
      const der = decodeSpkacBytes(spkac, encoding);
      const root = derReadNode(der, 0);
      const top = derChildren(der, root);
      if (top.length < 3) return false;
      const pkacNode = top[0]!;
      const algNode = top[1]!;
      const sigNode = top[2]!;
      const pkacKids = derChildren(der, pkacNode);
      if (pkacKids.length < 2) return false;
      const spki = pkacKids[0]!;
      const pem = wrapPublicKeyPem(Buffer.from(der.subarray(spki.start, spki.end)));
      const pubKey = internal.createPublicKey(pem);
      const algId = derParseAlgId(der, algNode);
      const digest = SPKAC_OID_TO_ALG[algId.oid] ?? "sha256";
      const pkacBytes = Buffer.from(der.subarray(pkacNode.start, pkacNode.end));
      const sigStart = sigNode.contentStart < sigNode.end ? sigNode.contentStart + 1 : sigNode.contentStart;
      const sigBytes = Buffer.from(der.subarray(sigStart, sigNode.end));
      return internal._verifyKey(digest, pkacBytes, pubKey, sigBytes);
    } catch {
      return false;
    }
  }

  exportChallenge(spkac: string | ArrayBuffer | ArrayBufferView, encoding?: TextEnc): Buffer {
    return Certificate.exportChallenge(spkac, encoding);
  }

  exportPublicKey(spkac: string | ArrayBuffer | ArrayBufferView, encoding?: TextEnc): Buffer {
    return Certificate.exportPublicKey(spkac, encoding);
  }

  verifySpkac(spkac: string | ArrayBuffer | ArrayBufferView, encoding?: TextEnc): boolean {
    return Certificate.verifySpkac(spkac, encoding);
  }
}

// --------------------------------------------------------- X509Certificate

interface X509InfoJson {
  subject: string;
  issuer: string;
  validFrom: string;
  validTo: string;
  fingerprint: string;
  fingerprint256: string;
  fingerprint512: string;
  serialNumber: string;
  ca: boolean;
  signatureAlgorithmOid: string;
  signatureAlgorithm: string | null;
  subjectAltName: string | null;
  rawB64: string;
  publicKeyPem: string;
  pem: string;
}

export class X509Certificate {
  private readonly _bytes: Buffer;
  private readonly _info: X509InfoJson;
  private readonly _der: ParsedX509Der;
  readonly subject: string;
  readonly issuer: string;
  readonly subjectAltName: string | undefined;
  readonly infoAccess: string | undefined = undefined;
  readonly validFrom: string;
  readonly validTo: string;
  readonly validFromDate: Date;
  readonly validToDate: Date;
  readonly fingerprint: string;
  readonly fingerprint256: string;
  readonly fingerprint512: string;
  readonly serialNumber: string;
  readonly raw: Buffer;
  readonly ca: boolean;
  readonly keyUsage: string[] | undefined = undefined;
  readonly signatureAlgorithm: string | undefined;
  readonly signatureAlgorithmOid: string;
  readonly issuerCertificate: X509Certificate | undefined = undefined;
  readonly publicKey: KeyObj;

  constructor(buffer: string | Uint8Array | ArrayBuffer) {
    this._bytes = toBytes(buffer);
    const parsed = JSON.parse(internal._x509Info(this._bytes)) as X509InfoJson;
    this._info = parsed;
    this.subject = parsed.subject;
    this.issuer = parsed.issuer;
    this.subjectAltName = parsed.subjectAltName ?? undefined;
    this.validFrom = parsed.validFrom;
    this.validTo = parsed.validTo;
    this.validFromDate = new Date(parsed.validFrom);
    this.validToDate = new Date(parsed.validTo);
    this.fingerprint = parsed.fingerprint;
    this.fingerprint256 = parsed.fingerprint256;
    this.fingerprint512 = parsed.fingerprint512;
    this.serialNumber = parsed.serialNumber.toUpperCase();
    this.raw = Buffer.from(parsed.rawB64, "base64");
    this._der = parseX509Der(this.raw);
    this.ca = parsed.ca;
    this.signatureAlgorithm = parsed.signatureAlgorithm ?? undefined;
    this.signatureAlgorithmOid = parsed.signatureAlgorithmOid;
    this.publicKey = internal.createPublicKey(parsed.publicKeyPem);
  }

  get version(): number {
    return this._der.version;
  }

  get subjectName(): X509Name {
    return this._der.subjectName;
  }

  get issuerName(): X509Name {
    return this._der.issuerName;
  }

  get extensions(): X509Extension[] {
    return this._der.extensions;
  }

  get tbs(): Buffer {
    return this._der.tbs;
  }

  get signature(): X509Signature {
    return this._der.signature;
  }

  checkEmail(email: string): string | undefined {
    const san = this.subjectAltName;
    if (!san) return undefined;
    const parts = san.split(", ");
    for (let i = 0; i < parts.length; i++) {
      const p = parts[i]!;
      if (p.startsWith("email:") && p.slice(6).toLowerCase() === email.toLowerCase()) {
        return p.slice(6);
      }
    }
    return undefined;
  }

  checkHost(name: string): string | undefined {
    const target = name.toLowerCase();
    const san = this.subjectAltName;
    if (san) {
      const parts = san.split(", ");
      for (let i = 0; i < parts.length; i++) {
        const p = parts[i]!;
        if (!p.startsWith("DNS:")) continue;
        const host = p.slice(4).toLowerCase();
        if (host === target) return p.slice(4);
        if (host.startsWith("*.")) {
          const suffix = host.slice(1);
          if (target.endsWith(suffix) && target.indexOf(".") === target.length - suffix.length) {
            return p.slice(4);
          }
        }
      }
    }
    return undefined;
  }

  checkIP(ip: string): string | undefined {
    const san = this.subjectAltName;
    if (!san) return undefined;
    const parts = san.split(", ");
    for (let i = 0; i < parts.length; i++) {
      const p = parts[i]!;
      if (p.startsWith("IP Address:") && p.slice(11) === ip) {
        return ip;
      }
    }
    return undefined;
  }

  checkIssued(otherCert: X509Certificate): boolean {
    if (this.issuer !== otherCert.subject) return false;
    return this.verify(otherCert.publicKey);
  }

  checkPrivateKey(privateKey: KeyObj): boolean {
    return internal._x509CheckPrivateKey(this._bytes, privateKey);
  }

  verify(publicKey: KeyObj): boolean {
    return internal._x509Verify(this._bytes, publicKey);
  }

  toJSON(): string {
    return this._info.pem;
  }

  toString(): string {
    return this._info.pem;
  }

  toLegacyObject(): {
    subject: string;
    issuer: string;
    valid_from: string;
    valid_to: string;
    fingerprint: string;
    fingerprint256: string;
    fingerprint512: string;
    serialNumber: string;
    raw: Buffer;
  } {
    return {
      subject: this.subject,
      issuer: this.issuer,
      valid_from: this.validFrom,
      valid_to: this.validTo,
      fingerprint: this.fingerprint,
      fingerprint256: this.fingerprint256,
      fingerprint512: this.fingerprint512,
      serialNumber: this.serialNumber,
      raw: this.raw,
    };
  }
}

// --------------------------------------------------- generateX509Certificate

const X509_ATTR_OIDS: Record<string, string> = {
  CN: "2.5.4.3",
  commonName: "2.5.4.3",
  C: "2.5.4.6",
  countryName: "2.5.4.6",
  L: "2.5.4.7",
  localityName: "2.5.4.7",
  ST: "2.5.4.8",
  stateOrProvinceName: "2.5.4.8",
  O: "2.5.4.10",
  organizationName: "2.5.4.10",
  OU: "2.5.4.11",
  organizationalUnitName: "2.5.4.11",
  serialNumber: "2.5.4.5",
  title: "2.5.4.12",
  givenName: "2.5.4.42",
  GN: "2.5.4.42",
  surname: "2.5.4.4",
  SN: "2.5.4.4",
  DC: "0.9.2342.19200300.100.1.25",
  domainComponent: "0.9.2342.19200300.100.1.25",
  emailAddress: "1.2.840.113549.1.9.1",
};

function derEncodeLength(len: number): Buffer {
  if (len < 0x80) return Buffer.from([len]);
  const bytes: number[] = [];
  let n = len;
  while (n > 0) {
    bytes.unshift(n & 0xff);
    n = Math.floor(n / 256);
  }
  bytes.unshift(0x80 | bytes.length);
  return Buffer.from(bytes);
}

function derWrap(tag: number, content: Buffer): Buffer {
  return Buffer.concat([Buffer.from([tag]), derEncodeLength(content.length), content]);
}

function derSeq(items: Buffer[]): Buffer {
  return derWrap(0x30, Buffer.concat(items));
}

function derSet(items: Buffer[]): Buffer {
  return derWrap(0x31, Buffer.concat(items));
}

function derEncodeOid(oid: string): Buffer {
  const parts = oid.split(".");
  if (parts.length < 2) {
    throw invalidArgValue("oid", oid, "must be a valid dotted OID");
  }
  const first = Number(parts[0]!);
  const second = Number(parts[1]!);
  if (!Number.isInteger(first) || !Number.isInteger(second) || first < 0 || second < 0) {
    throw invalidArgValue("oid", oid, "must be a valid dotted OID");
  }
  const out: number[] = [first * 40 + second];
  for (let i = 2; i < parts.length; i++) {
    let val = Number(parts[i]!);
    if (!Number.isInteger(val) || val < 0) {
      throw invalidArgValue("oid", oid, "must be a valid dotted OID");
    }
    if (val === 0) {
      out.push(0);
      continue;
    }
    const enc: number[] = [];
    while (val > 0) {
      enc.unshift(val & 0x7f);
      val = Math.floor(val / 128);
    }
    for (let j = 0; j < enc.length - 1; j++) {
      enc[j] = enc[j]! | 0x80;
    }
    for (let j = 0; j < enc.length; j++) out.push(enc[j]!);
  }
  return derWrap(0x06, Buffer.from(out));
}

function derEncodeIntegerBytes(raw: Buffer): Buffer {
  let start = 0;
  while (start < raw.length - 1 && raw[start] === 0) start++;
  let trimmed = raw.subarray(start);
  if (trimmed.length === 0) trimmed = Buffer.from([0]);
  if ((trimmed[0]! & 0x80) !== 0) {
    return derWrap(0x02, Buffer.concat([Buffer.from([0]), trimmed]));
  }
  return derWrap(0x02, Buffer.from(trimmed));
}

function derEncodeBigInt(value: bigint): Buffer {
  if (value < 0n) {
    throw outOfRange("options.serialNumber", ">= 0", Number(value));
  }
  if (value === 0n) return derWrap(0x02, Buffer.from([0]));
  let hex = value.toString(16);
  if (hex.length % 2 !== 0) hex = "0" + hex;
  return derEncodeIntegerBytes(Buffer.from(hex, "hex"));
}

function derEncodeBitString(bytes: Buffer): Buffer {
  return derWrap(0x03, Buffer.concat([Buffer.from([0]), bytes]));
}

function derPad2(n: number): string {
  return n < 10 ? "0" + String(n) : String(n);
}

function derEncodeTime(input: Date | number | string): Buffer {
  const d = input instanceof Date ? input : new Date(input);
  const ms = d.getTime();
  if (Number.isNaN(ms)) {
    throw invalidArgValue("validity", input, "must be a valid Date");
  }
  const year = d.getUTCFullYear();
  const rest =
    derPad2(d.getUTCMonth() + 1) +
    derPad2(d.getUTCDate()) +
    derPad2(d.getUTCHours()) +
    derPad2(d.getUTCMinutes()) +
    derPad2(d.getUTCSeconds()) +
    "Z";
  if (year >= 1950 && year <= 2049) {
    const yy = derPad2(year % 100);
    return derWrap(0x17, Buffer.from(yy + rest, "ascii"));
  }
  const yyyy = String(year).padStart(4, "0");
  return derWrap(0x18, Buffer.from(yyyy + rest, "ascii"));
}

export interface X509NameEntry {
  name?: string;
  oid?: string;
  value: string;
}

export interface X509BasicConstraintsExtension {
  type: "basicConstraints";
  critical?: boolean;
  ca?: boolean;
  pathLenConstraint?: number;
}

export interface X509SubjectAltNameEntry {
  type: "dns" | "ip" | "email" | "uri";
  value: string;
}

export interface X509SubjectAltNameExtension {
  type: "subjectAltName";
  critical?: boolean;
  names?: Array<X509SubjectAltNameEntry | string>;
}

export interface X509CustomExtension {
  type?: "custom";
  oid: string;
  critical?: boolean;
  value: Uint8Array | ArrayBuffer;
}

export interface X509ExtensionInput {
  type?: "basicConstraints" | "subjectAltName" | "custom";
  critical?: boolean;
  ca?: boolean;
  pathLenConstraint?: number;
  names?: Array<X509SubjectAltNameEntry | string>;
  oid?: string;
  value?: Uint8Array | ArrayBuffer;
}

export interface X509SignatureOptions {
  key: KeyObj | string | Uint8Array;
  digest?: string | null;
}

export interface GenerateX509CertificateOptions {
  publicKey: KeyObj | string | Uint8Array;
  subject: X509NameEntry[] | Uint8Array | ArrayBuffer;
  issuer?: X509Certificate | X509NameEntry[] | Uint8Array | ArrayBuffer;
  serialNumber: bigint | Uint8Array | ArrayBuffer;
  notBefore: Date | number | string;
  notAfter: Date | number | string;
  signature: X509SignatureOptions;
  extensions?: X509ExtensionInput[];
}

function derEncodeNameEntries(entries: X509NameEntry[] | Uint8Array | ArrayBuffer): Buffer {
  if (entries instanceof Uint8Array) return Buffer.from(entries);
  if (entries instanceof ArrayBuffer) return Buffer.from(new Uint8Array(entries));
  if (!Array.isArray(entries)) {
    throw invalidArgType("options.subject", ["Array", "Buffer", "TypedArray", "ArrayBuffer"], entries);
  }
  const rdns: Buffer[] = [];
  for (let i = 0; i < entries.length; i++) {
    const entry = entries[i]!;
    const oidStr = entry.oid ?? (entry.name ? (X509_ATTR_OIDS[entry.name] ?? entry.name) : "");
    if (!oidStr) {
      throw new NodeTypeError("ERR_MISSING_OPTION", `options.subject[${i}].name is required`);
    }
    const strTag = oidStr === "2.5.4.6" ? 0x13 : 0x0c; // Country = PrintableString, others = UTF8String
    const atv = derSeq([derEncodeOid(oidStr), derWrap(strTag, Buffer.from(entry.value, "utf8"))]);
    rdns.push(derSet([atv]));
  }
  return derSeq(rdns);
}

function parseIpv4Bytes(ip: string): Buffer | null {
  const parts = ip.split(".");
  if (parts.length !== 4) return null;
  const out = Buffer.alloc(4);
  for (let i = 0; i < 4; i++) {
    const n = Number(parts[i]!);
    if (!Number.isInteger(n) || n < 0 || n > 255) return null;
    out[i] = n;
  }
  return out;
}

function derEncodeExtension(ext: X509ExtensionInput): Buffer {
  let oid = "";
  let critical = ext.critical === true;
  let extValue: Buffer;
  if (ext.type === "basicConstraints") {
    oid = "2.5.29.19";
    const items: Buffer[] = [];
    if (ext.ca === true) {
      items.push(derWrap(0x01, Buffer.from([0xff])));
    }
    if (ext.pathLenConstraint !== undefined) {
      items.push(derEncodeBigInt(BigInt(ext.pathLenConstraint)));
    }
    extValue = derSeq(items);
  } else if (ext.type === "subjectAltName") {
    oid = "2.5.29.17";
    const items: Buffer[] = [];
    const names = ext.names ?? [];
    for (let i = 0; i < names.length; i++) {
      const item = names[i]!;
      let kind: string;
      let val: string;
      if (typeof item === "string") {
        const colon = item.indexOf(":");
        if (colon < 0) {
          kind = "dns";
          val = item;
        } else {
          kind = item.slice(0, colon).toLowerCase();
          val = item.slice(colon + 1);
        }
      } else {
        kind = item.type.toLowerCase();
        val = item.value;
      }
      if (kind === "dns") {
        items.push(derWrap(0x82, Buffer.from(val, "ascii")));
      } else if (kind === "email" || kind === "rfc822") {
        items.push(derWrap(0x81, Buffer.from(val, "ascii")));
      } else if (kind === "uri") {
        items.push(derWrap(0x86, Buffer.from(val, "ascii")));
      } else if (kind === "ip" || kind === "ip address") {
        const v4 = parseIpv4Bytes(val);
        if (v4 !== null) {
          items.push(derWrap(0x87, v4));
        }
      }
    }
    extValue = derSeq(items);
  } else {
    if (!ext.oid) {
      throw new NodeTypeError("ERR_MISSING_OPTION", "extension oid is required");
    }
    oid = ext.oid;
    extValue = ext.value !== undefined ? toBytes(ext.value) : Buffer.alloc(0);
  }
  const fields: Buffer[] = [derEncodeOid(oid)];
  if (critical) fields.push(derWrap(0x01, Buffer.from([0xff])));
  fields.push(derWrap(0x04, extValue));
  return derSeq(fields);
}

function signatureAlgIdFor(keyType: string, digest: string | null | undefined): { algId: Buffer; signDigest: string } {
  const kt = keyType.toLowerCase();
  if (kt === "ed25519") {
    return { algId: derSeq([derEncodeOid("1.3.101.112")]), signDigest: "" };
  }
  if (!digest) {
    throw new NodeTypeError("ERR_MISSING_OPTION", "options.signature.digest is required");
  }
  const d = digest.toLowerCase().replace("-", "");
  if (kt === "rsa") {
    let oid = "";
    if (d === "sha256") oid = "1.2.840.113549.1.1.11";
    else if (d === "sha384") oid = "1.2.840.113549.1.1.12";
    else if (d === "sha512") oid = "1.2.840.113549.1.1.13";
    else if (d === "sha1") oid = "1.2.840.113549.1.1.5";
    else throw invalidArgValue("options.signature.digest", digest, "unsupported digest algorithm");
    return { algId: derSeq([derEncodeOid(oid), Buffer.from([0x05, 0x00])]), signDigest: d };
  }
  if (kt === "ec") {
    let oid = "";
    if (d === "sha256") oid = "1.2.840.10045.4.3.2";
    else if (d === "sha384") oid = "1.2.840.10045.4.3.3";
    else if (d === "sha512") oid = "1.2.840.10045.4.3.4";
    else if (d === "sha1") oid = "1.2.840.10045.4.1";
    else throw invalidArgValue("options.signature.digest", digest, "unsupported digest algorithm");
    return { algId: derSeq([derEncodeOid(oid)]), signDigest: d };
  }
  throw invalidArgValue("options.signature.key", keyType, "unsupported asymmetric key type for X.509 signing");
}

export function generateX509CertificateSync(options: GenerateX509CertificateOptions): X509Certificate {
  if (!options || typeof options !== "object") {
    throw invalidArgType("options", "object", options);
  }
  if (options.publicKey === undefined) {
    throw new NodeTypeError("ERR_MISSING_OPTION", "options.publicKey is required");
  }
  if (options.subject === undefined) {
    throw new NodeTypeError("ERR_MISSING_OPTION", "options.subject is required");
  }
  if (options.serialNumber === undefined) {
    throw new NodeTypeError("ERR_MISSING_OPTION", "options.serialNumber is required");
  }
  if (options.notBefore === undefined) {
    throw new NodeTypeError("ERR_MISSING_OPTION", "options.notBefore is required");
  }
  if (options.notAfter === undefined) {
    throw new NodeTypeError("ERR_MISSING_OPTION", "options.notAfter is required");
  }
  if (!options.signature || typeof options.signature !== "object") {
    throw new NodeTypeError("ERR_MISSING_OPTION", "options.signature is required");
  }
  if (options.signature.key === undefined) {
    throw new NodeTypeError("ERR_MISSING_OPTION", "options.signature.key is required");
  }

  const pubKey = toPublicKeyObj(options.publicKey);
  const spkiDer = pubKey.export({ format: "der" });
  const privKey = toPrivateKeyObj(options.signature.key);
  const { algId, signDigest } = signatureAlgIdFor(privKey.asymmetricKeyType, options.signature.digest);

  const versionDer = derWrap(0xa0, derWrap(0x02, Buffer.from([2]))); // v3
  const serialDer =
    typeof options.serialNumber === "bigint"
      ? derEncodeBigInt(options.serialNumber)
      : derEncodeIntegerBytes(toBytes(options.serialNumber));
  const subjectDer = derEncodeNameEntries(options.subject);
  let issuerDer: Buffer;
  if (options.issuer === undefined) {
    issuerDer = subjectDer;
  } else if (options.issuer instanceof X509Certificate) {
    issuerDer = options.issuer.subjectName.raw;
  } else {
    issuerDer = derEncodeNameEntries(options.issuer);
  }
  const validityDer = derSeq([derEncodeTime(options.notBefore), derEncodeTime(options.notAfter)]);

  const tbsItems: Buffer[] = [
    versionDer,
    serialDer,
    algId,
    issuerDer,
    validityDer,
    subjectDer,
    spkiDer,
  ];
  if (options.extensions && options.extensions.length > 0) {
    const extList: Buffer[] = [];
    for (let i = 0; i < options.extensions.length; i++) {
      extList.push(derEncodeExtension(options.extensions[i]!));
    }
    tbsItems.push(derWrap(0xa3, derSeq(extList)));
  }

  const tbsDer = derSeq(tbsItems);
  const sigBytes = internal._signKey(signDigest, tbsDer, privKey);
  const certDer = derSeq([tbsDer, algId, derEncodeBitString(sigBytes)]);
  return new X509Certificate(certDer);
}

export function generateX509Certificate(
  options: GenerateX509CertificateOptions,
  callback: (err: Error | null, cert: X509Certificate) => void,
): void {
  if (typeof callback !== "function") {
    throw invalidArgType("callback", "function", callback);
  }
  try {
    const cert = generateX509CertificateSync(options);
    queueMicrotask(() => callback(null, cert));
  } catch (err) {
    queueMicrotask(() => callback(err as Error, undefined as unknown as X509Certificate));
  }
}

// ------------------------------------------------------------------- argon2

export type Argon2Algorithm = "argon2d" | "argon2i" | "argon2id";
export type CryptoBinaryLike = string | Uint8Array | ArrayBuffer | ArrayBufferView;

export interface Argon2Parameters {
  message: CryptoBinaryLike;
  nonce: CryptoBinaryLike;
  parallelism: number;
  tagLength: number;
  memory: number;
  passes: number;
  secret?: CryptoBinaryLike;
  associatedData?: CryptoBinaryLike;
}

function binaryLikeToBuf(val: CryptoBinaryLike | undefined, name: string): Buffer {
  if (typeof val === "string") return Buffer.from(val, "utf8");
  if (val instanceof Uint8Array) return Buffer.from(val);
  if (val instanceof ArrayBuffer) return Buffer.from(new Uint8Array(val));
  if (ArrayBuffer.isView(val)) {
    return Buffer.from(val.buffer as ArrayBuffer, val.byteOffset, val.byteLength);
  }
  throw invalidArgType(name, ["string", "ArrayBuffer", "Buffer", "TypedArray", "DataView"], val);
}

function binaryOnlyToBuf(val: Uint8Array | ArrayBuffer | ArrayBufferView | unknown, name: string): Buffer {
  if (val instanceof Uint8Array) return Buffer.from(val);
  if (val instanceof ArrayBuffer) return Buffer.from(new Uint8Array(val));
  if (ArrayBuffer.isView(val)) {
    return Buffer.from(val.buffer as ArrayBuffer, val.byteOffset, val.byteLength);
  }
  throw invalidArgType(name, ["ArrayBuffer", "TypedArray", "DataView", "Buffer"], val);
}

export function argon2Sync(algorithm: string, parameters: Argon2Parameters): Buffer {
  let typeId = -1;
  if (algorithm === "argon2d") typeId = 0;
  else if (algorithm === "argon2i") typeId = 1;
  else if (algorithm === "argon2id") typeId = 2;
  else {
    throw invalidArgValue("algorithm", algorithm, "must be one of: 'argon2d', 'argon2i', 'argon2id'");
  }
  if (!parameters || typeof parameters !== "object") {
    throw invalidArgType("parameters", "object", parameters);
  }
  const msgBuf = binaryLikeToBuf(parameters.message, "parameters.message");
  const nonceBuf = binaryLikeToBuf(parameters.nonce, "parameters.nonce");
  if (nonceBuf.byteLength < 8 || nonceBuf.byteLength > 4294967295) {
    throw outOfRange("parameters.nonce.byteLength", ">= 8 && <= 4294967295", nonceBuf.byteLength);
  }
  const parallelism = parameters.parallelism;
  if (typeof parallelism !== "number") {
    throw invalidArgType("parameters.parallelism", "number", parallelism);
  }
  if (!Number.isInteger(parallelism) || parallelism < 1 || parallelism > 16777215) {
    throw outOfRange("parameters.parallelism", ">= 1 && <= 16777215", parallelism);
  }
  const tagLength = parameters.tagLength;
  if (typeof tagLength !== "number") {
    throw invalidArgType("parameters.tagLength", "number", tagLength);
  }
  if (!Number.isInteger(tagLength) || tagLength < 4 || tagLength > 2147483647) {
    throw outOfRange("parameters.tagLength", ">= 4 && <= 2147483647", tagLength);
  }
  const memory = parameters.memory;
  if (typeof memory !== "number") {
    throw invalidArgType("parameters.memory", "number", memory);
  }
  const minMem = 8 * parallelism;
  if (!Number.isInteger(memory) || memory < minMem || memory > 4294967295) {
    throw outOfRange("parameters.memory", `>= ${minMem} && <= 4294967295`, memory);
  }
  const passes = parameters.passes;
  if (typeof passes !== "number") {
    throw invalidArgType("parameters.passes", "number", passes);
  }
  if (!Number.isInteger(passes) || passes < 1 || passes > 4294967295) {
    throw outOfRange("parameters.passes", ">= 1 && <= 4294967295", passes);
  }
  const secretBuf =
    parameters.secret !== undefined
      ? binaryLikeToBuf(parameters.secret, "parameters.secret")
      : Buffer.alloc(0);
  const adBuf =
    parameters.associatedData !== undefined
      ? binaryLikeToBuf(parameters.associatedData, "parameters.associatedData")
      : Buffer.alloc(0);
  return internal._argon2(
    typeId,
    msgBuf,
    nonceBuf,
    secretBuf,
    adBuf,
    parallelism,
    tagLength,
    memory,
    passes,
  );
}

export function argon2(
  algorithm: string,
  parameters: Argon2Parameters,
  callback: (err: Error | null, derivedKey: Buffer) => void,
): void {
  if (typeof callback !== "function") {
    throw invalidArgType("callback", "function", callback);
  }
  try {
    const derived = argon2Sync(algorithm, parameters);
    queueMicrotask(() => callback(null, derived));
  } catch (err) {
    queueMicrotask(() => callback(err as Error, Buffer.alloc(0)));
  }
}

// -------------------------------------------------------------- parsePKCS12

export interface ParsePKCS12Options {
  passphrase?: CryptoBinaryLike;
}

export interface ParsedPKCS12 {
  privateKey: KeyObj | null;
  certificate: X509Certificate | null;
  additionalCertificates: X509Certificate[];
}

interface ParsedPKCS12Json {
  privateKeyPem: string | null;
  certificatePem: string | null;
  additionalCertificatesPem: string[];
}

export function parsePKCS12(
  bundle: Uint8Array | ArrayBuffer | ArrayBufferView,
  options?: ParsePKCS12Options,
): ParsedPKCS12 {
  const bundleBuf = binaryOnlyToBuf(bundle, "bundle");
  let pass = "";
  let hasPass = false;
  if (options !== undefined) {
    if (options === null || typeof options !== "object") {
      throw invalidArgType("options", "object", options);
    }
    if (options.passphrase !== undefined) {
      hasPass = true;
      pass =
        typeof options.passphrase === "string"
          ? options.passphrase
          : binaryLikeToBuf(options.passphrase, "options.passphrase").toString("utf8");
    }
  }
  const parsed = JSON.parse(internal._parsePKCS12(bundleBuf, pass, hasPass)) as ParsedPKCS12Json;
  const privateKey = parsed.privateKeyPem !== null ? internal.createPrivateKey(parsed.privateKeyPem) : null;
  const certificate = parsed.certificatePem !== null ? new X509Certificate(parsed.certificatePem) : null;
  const additionalCertificates: X509Certificate[] = [];
  for (let i = 0; i < parsed.additionalCertificatesPem.length; i++) {
    additionalCertificates.push(new X509Certificate(parsed.additionalCertificatesPem[i]!));
  }
  return { privateKey, certificate, additionalCertificates };
}

// ------------------------------------------------- encapsulate / decapsulate

export interface EncapsulateResult {
  sharedKey: Buffer;
  ciphertext: Buffer;
}

function encapSync(key: KeyObj | string | Uint8Array): EncapsulateResult {
  const keyObj = toPublicKeyObj(key);
  const packed = internal._encapsulate(keyObj);
  const skLen =
    (packed[0]! | (packed[1]! << 8) | (packed[2]! << 16) | (packed[3]! << 24)) >>> 0;
  const sharedKey = Buffer.from(packed.subarray(4, 4 + skLen));
  const ciphertext = Buffer.from(packed.subarray(4 + skLen));
  return { sharedKey, ciphertext };
}

export function encapsulate(key: KeyObj | string | Uint8Array): EncapsulateResult;
export function encapsulate(
  key: KeyObj | string | Uint8Array,
  callback: (err: Error | null, result: EncapsulateResult) => void,
): void;
export function encapsulate(
  key: KeyObj | string | Uint8Array,
  callback?: (err: Error | null, result: EncapsulateResult) => void,
): EncapsulateResult | void {
  if (callback === undefined) {
    return encapSync(key);
  }
  if (typeof callback !== "function") {
    throw invalidArgType("callback", "function", callback);
  }
  try {
    const res = encapSync(key);
    queueMicrotask(() => callback(null, res));
  } catch (err) {
    queueMicrotask(() =>
      callback(err as Error, { sharedKey: Buffer.alloc(0), ciphertext: Buffer.alloc(0) }),
    );
  }
}

function decapSync(key: KeyObj | string | Uint8Array, ciphertext: CryptoBinaryLike): Buffer {
  const keyObj = toPrivateKeyObj(key);
  const ctBuf = binaryLikeToBuf(ciphertext, "ciphertext");
  return internal._decapsulate(keyObj, ctBuf);
}

export function decapsulate(key: KeyObj | string | Uint8Array, ciphertext: CryptoBinaryLike): Buffer;
export function decapsulate(
  key: KeyObj | string | Uint8Array,
  ciphertext: CryptoBinaryLike,
  callback: (err: Error | null, sharedKey: Buffer) => void,
): void;
export function decapsulate(
  key: KeyObj | string | Uint8Array,
  ciphertext: CryptoBinaryLike,
  callback?: (err: Error | null, sharedKey: Buffer) => void,
): Buffer | void {
  if (callback === undefined) {
    return decapSync(key, ciphertext);
  }
  if (typeof callback !== "function") {
    throw invalidArgType("callback", "function", callback);
  }
  try {
    const sk = decapSync(key, ciphertext);
    queueMicrotask(() => callback(null, sk));
  } catch (err) {
    queueMicrotask(() => callback(err as Error, Buffer.alloc(0)));
  }
}

