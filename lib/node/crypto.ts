// `node:crypto` overlay over `tsllvm:internal/crypto` (BoringSSL).
// Adds `constants`, `hkdf`/`hkdfSync`, `pbkdf2`, `randomUUIDv7`,
// `randomFill`/`randomFillSync`, `generateKey`/`generateKeySync`,
// `prng`/`rng`/`pseudoRandomBytes`, `getHashes`, `getCiphers`, `getCurves`,
// `getMacs`, `getCipherInfo`, `getFips`, `fips`, and `webcrypto`.

import * as internal from "tsllvm:internal/crypto";
import { NodeRangeError, invalidArgType, outOfRange } from "./internal/errors.ts";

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
