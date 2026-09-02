// tsc-diverges: TS2339 -- `generateKey("Ed25519", ...)` has no overload of its
// own in node's types, so tsc answers `CryptoKey | CryptoKeyPair` and reading
// `.publicKey` off it is an error there. Node and bun both answer the pair, and
// so does this; only the declaration is behind.
//
// `crypto.subtle`, the Web Crypto API. Everything here has to be byte-identical
// to node, which means the printed values come from fixed keys and fixed
// inputs; a generated key can only have its round trip checked.
//
// The ordering at the bottom is the point of the whole design: node runs these
// on a threadpool, so a `.then` on a digest lands after the microtask queue has
// drained, and this does too.

// Top-level `await` needs the file to be a module, which is what tsc asks for
// and what node treats it as anyway.
export {};

const enc = new TextEncoder();
const dec = new TextDecoder();

function hex(b: ArrayBuffer): string {
  const u = new Uint8Array(b);
  let out = "";
  for (let i = 0; i < u.length; i++) out += u[i]!.toString(16).padStart(2, "0");
  return out;
}

const msg = enc.encode("the quick brown fox");

// The four digests the specification names, with their hyphens.
console.log(hex(await crypto.subtle.digest("SHA-1", enc.encode("abc"))));
console.log(hex(await crypto.subtle.digest("SHA-256", enc.encode("abc"))));
console.log(hex(await crypto.subtle.digest("SHA-384", enc.encode("abc"))));
console.log(hex(await crypto.subtle.digest({ name: "SHA-512" }, enc.encode("abc"))));
console.log(hex(await crypto.subtle.digest("SHA-256", enc.encode(""))));

// A fixed key and a fixed iv, so the ciphertext is a value to compare rather
// than a round trip.
const rawKey = new Uint8Array(32);
for (let i = 0; i < 32; i++) rawKey[i] = i;
const iv12 = new Uint8Array(12);
for (let i = 0; i < 12; i++) iv12[i] = i + 1;
const iv16 = new Uint8Array(16);
for (let i = 0; i < 16; i++) iv16[i] = i;

const gcm = await crypto.subtle.importKey("raw", rawKey, { name: "AES-GCM" }, false, ["encrypt", "decrypt"]);
const sealed = await crypto.subtle.encrypt({ name: "AES-GCM", iv: iv12 }, gcm, msg);
console.log("gcm:", hex(sealed));
console.log("gcm back:", dec.decode(new Uint8Array(await crypto.subtle.decrypt({ name: "AES-GCM", iv: iv12 }, gcm, sealed))));
// The additional data is authenticated and not encrypted, so it changes the
// tag and not the body.
const withAad = await crypto.subtle.encrypt(
  { name: "AES-GCM", iv: iv12, additionalData: enc.encode("header") }, gcm, msg);
console.log("gcm aad:", hex(withAad));
console.log("gcm 96-bit tag:", hex(await crypto.subtle.encrypt(
  { name: "AES-GCM", iv: iv12, tagLength: 96 }, gcm, msg)));
// A tag that does not check out rejects rather than answering wrong bytes.
const tampered = new Uint8Array(sealed);
tampered[0] = tampered[0]! ^ 1;
try {
  await crypto.subtle.decrypt({ name: "AES-GCM", iv: iv12 }, gcm, tampered);
  console.log("never reached");
} catch (e) {
  console.log("gcm tampered:", e instanceof Error);
}

const cbc = await crypto.subtle.importKey("raw", rawKey, { name: "AES-CBC" }, false, ["encrypt", "decrypt"]);
const cbcCt = await crypto.subtle.encrypt({ name: "AES-CBC", iv: iv16 }, cbc, msg);
console.log("cbc:", hex(cbcCt));
console.log("cbc back:", dec.decode(new Uint8Array(await crypto.subtle.decrypt({ name: "AES-CBC", iv: iv16 }, cbc, cbcCt))));

const ctr = await crypto.subtle.importKey("raw", rawKey, { name: "AES-CTR" }, false, ["encrypt", "decrypt"]);
const ctrCt = await crypto.subtle.encrypt({ name: "AES-CTR", counter: iv16, length: 64 }, ctr, msg);
console.log("ctr:", hex(ctrCt));
console.log("ctr back:", dec.decode(new Uint8Array(await crypto.subtle.decrypt({ name: "AES-CTR", counter: iv16, length: 64 }, ctr, ctrCt))));

// RFC 4231's fourth test vector, and the verification either way.
const mac = await crypto.subtle.importKey("raw", enc.encode("key"), { name: "HMAC", hash: "SHA-256" }, false, ["sign", "verify"]);
const macSig = await crypto.subtle.sign("HMAC", mac, enc.encode("The quick brown fox jumps over the lazy dog"));
console.log("hmac:", hex(macSig));
console.log("hmac ok:", await crypto.subtle.verify("HMAC", mac, macSig, enc.encode("The quick brown fox jumps over the lazy dog")));
console.log("hmac bad:", await crypto.subtle.verify("HMAC", mac, macSig, enc.encode("other")));

// PBKDF2 and HKDF against fixed inputs, both as bits and as a key.
const pw = await crypto.subtle.importKey("raw", enc.encode("password"), { name: "PBKDF2" }, false, ["deriveBits", "deriveKey"]);
console.log("pbkdf2:", hex(await crypto.subtle.deriveBits(
  { name: "PBKDF2", salt: enc.encode("salt"), iterations: 4096, hash: "SHA-256" }, pw, 256)));
const ikm = await crypto.subtle.importKey("raw", enc.encode("input key material"), { name: "HKDF" }, false, ["deriveBits"]);
console.log("hkdf:", hex(await crypto.subtle.deriveBits(
  { name: "HKDF", salt: enc.encode("salt"), info: enc.encode("info"), hash: "SHA-256" }, ikm, 256)));

const derived = await crypto.subtle.deriveKey(
  { name: "PBKDF2", salt: enc.encode("salt"), iterations: 1000, hash: "SHA-256" },
  pw, { name: "AES-GCM", length: 256 }, true, ["encrypt"]);
console.log("derived:", derived.type, derived.extractable);
console.log("derived raw:", hex(await crypto.subtle.exportKey("raw", derived)));

// A generated secret key is random, so what is checked is its shape and that
// it decrypts what it encrypted.
const aes = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, true, ["encrypt", "decrypt"]);
console.log("aes:", aes.type, aes.extractable, new Uint8Array(await crypto.subtle.exportKey("raw", aes)).length);
// A secret key is not half of anything, so it keeps the whole list.
console.log("aes usages:", aes.usages.join("|"));
const aesCt = await crypto.subtle.encrypt({ name: "AES-GCM", iv: iv12 }, aes, msg);
console.log("aes round trip:", dec.decode(new Uint8Array(await crypto.subtle.decrypt({ name: "AES-GCM", iv: iv12 }, aes, aesCt))));

// ECDSA: generate, sign, verify, and the same over a key that went out through
// spki and came back.
const ec = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign", "verify"]);
console.log("ecdsa:", ec.publicKey.type, ec.privateKey.type, ec.privateKey.extractable);
// The specification partitions the list rather than giving both halves all of
// it: a private key may sign and a public one may verify.
console.log("ecdsa usages:", ec.privateKey.usages.join("|"), ec.publicKey.usages.join("|"));
const ecSig = await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, ec.privateKey, msg);
console.log("ecdsa siglen:", new Uint8Array(ecSig).length);
console.log("ecdsa ok:", await crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, ec.publicKey, ecSig, msg));
console.log("ecdsa bad:", await crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, ec.publicKey, ecSig, enc.encode("other")));
const spki = await crypto.subtle.exportKey("spki", ec.publicKey);
const reimported = await crypto.subtle.importKey("spki", spki, { name: "ECDSA", namedCurve: "P-256" }, true, ["verify"]);
console.log("ecdsa spki:", await crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, reimported, ecSig, msg));
const pkcs8 = await crypto.subtle.exportKey("pkcs8", ec.privateKey);
const reprivate = await crypto.subtle.importKey("pkcs8", pkcs8, { name: "ECDSA", namedCurve: "P-256" }, true, ["sign"]);
const ecSig2 = await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, reprivate, msg);
console.log("ecdsa pkcs8:", await crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, ec.publicKey, ecSig2, msg));
console.log("ecdsa raw point:", new Uint8Array(await crypto.subtle.exportKey("raw", ec.publicKey)).length);

// Ed25519, whose signature is the same 64 bytes everywhere.
const ed = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
const edSig = await crypto.subtle.sign("Ed25519", ed.privateKey, msg);
console.log("ed25519:", new Uint8Array(edSig).length, new Uint8Array(await crypto.subtle.exportKey("raw", ed.publicKey)).length);
console.log("ed25519 ok:", await crypto.subtle.verify("Ed25519", ed.publicKey, edSig, msg));
console.log("ed25519 bad:", await crypto.subtle.verify("Ed25519", ed.publicKey, edSig, enc.encode("other")));

// The two agreements, checked by both sides reaching the same secret.
const x1 = await crypto.subtle.generateKey("X25519", true, ["deriveBits"]);
const x2 = await crypto.subtle.generateKey("X25519", true, ["deriveBits"]);
const xa = await crypto.subtle.deriveBits({ name: "X25519", public: x2.publicKey }, x1.privateKey, 256);
const xb = await crypto.subtle.deriveBits({ name: "X25519", public: x1.publicKey }, x2.privateKey, 256);
console.log("x25519:", hex(xa) === hex(xb), new Uint8Array(xa).length);

const d1 = await crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-256" }, true, ["deriveBits"]);
const d2 = await crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-256" }, true, ["deriveBits"]);
const da = await crypto.subtle.deriveBits({ name: "ECDH", public: d2.publicKey }, d1.privateKey, 256);
const db = await crypto.subtle.deriveBits({ name: "ECDH", public: d1.publicKey }, d2.privateKey, 256);
console.log("ecdh:", hex(da) === hex(db), new Uint8Array(da).length);

// The three RSA families over one 2048-bit key each.
const pkcs1 = await crypto.subtle.generateKey(
  { name: "RSASSA-PKCS1-v1_5", modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: "SHA-256" },
  true, ["sign", "verify"]);
const rsaSig = await crypto.subtle.sign("RSASSA-PKCS1-v1_5", pkcs1.privateKey, msg);
console.log("rsa pkcs1:", new Uint8Array(rsaSig).length,
  await crypto.subtle.verify("RSASSA-PKCS1-v1_5", pkcs1.publicKey, rsaSig, msg),
  await crypto.subtle.verify("RSASSA-PKCS1-v1_5", pkcs1.publicKey, rsaSig, enc.encode("other")));

const pss = await crypto.subtle.generateKey(
  { name: "RSA-PSS", modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: "SHA-256" },
  true, ["sign", "verify"]);
const pssSig = await crypto.subtle.sign({ name: "RSA-PSS", saltLength: 32 }, pss.privateKey, msg);
console.log("rsa pss:", await crypto.subtle.verify({ name: "RSA-PSS", saltLength: 32 }, pss.publicKey, pssSig, msg));

const oaep = await crypto.subtle.generateKey(
  { name: "RSA-OAEP", modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: "SHA-256" },
  true, ["encrypt", "decrypt"]);
const rsaCt = await crypto.subtle.encrypt({ name: "RSA-OAEP" }, oaep.publicKey, msg);
console.log("rsa oaep:", new Uint8Array(rsaCt).length,
  dec.decode(new Uint8Array(await crypto.subtle.decrypt({ name: "RSA-OAEP" }, oaep.privateKey, rsaCt))));

// A key that was imported as not extractable refuses to come back out.
try {
  await crypto.subtle.exportKey("raw", gcm);
  console.log("never reached");
} catch (e) {
  console.log("not extractable:", e instanceof Error);
}

// The whole reason these run on a threadpool: a digest settles after the
// microtask queue has drained, which is what node does and what a program that
// Wrapping a key, which is an export and an encrypt, and unwrapping one, which
// is a decrypt and an import. Both are one operation here rather than two
// promises chained: nothing between the halves is observable, and a second
// promise would queue behind whatever the first settled in front of.
//
// AES-KW is the wrapping algorithm neither `encrypt` nor `decrypt` reaches: a
// key wrap has no iv, takes a whole number of eight-byte blocks and answers
// eight bytes longer.
const kekBytes = new Uint8Array(32);
for (let i = 0; i < 32; i++) kekBytes[i] = i;
const dekBytes = new Uint8Array(32);
for (let i = 0; i < 32; i++) dekBytes[i] = 255 - i;
const kek = await crypto.subtle.importKey("raw", kekBytes, { name: "AES-KW" }, true,
                                          ["wrapKey", "unwrapKey"]);
const dek = await crypto.subtle.importKey("raw", dekBytes, { name: "AES-GCM" }, true, ["encrypt"]);
const wrapped = await crypto.subtle.wrapKey("raw", dek, kek, { name: "AES-KW" });
console.log("kw wrapped:", hex(wrapped));
const unwrapped = await crypto.subtle.unwrapKey("raw", wrapped, kek, { name: "AES-KW" },
                                                { name: "AES-GCM" }, true, ["encrypt"]);
console.log("kw back:", unwrapped.type,
            hex(await crypto.subtle.exportKey("raw", unwrapped)) === hex(dekBytes.buffer));

// A cipher as the wrapping algorithm, which is the other half of what the
// specification allows. The same key comes back out.
const gcmKek = await crypto.subtle.importKey("raw", new Uint8Array(16), { name: "AES-GCM" },
                                             true, ["wrapKey", "unwrapKey"]);
const wrapIv = new Uint8Array(12);
const gcmWrapped = await crypto.subtle.wrapKey("raw", dek, gcmKek, { name: "AES-GCM", iv: wrapIv });
console.log("gcm wrapped:", hex(gcmWrapped));
const gcmBack = await crypto.subtle.unwrapKey("raw", gcmWrapped, gcmKek,
                                              { name: "AES-GCM", iv: wrapIv },
                                              { name: "AES-GCM" }, true, ["encrypt"]);
console.log("gcm back:", hex(await crypto.subtle.exportKey("raw", gcmBack)));

// An asymmetric key wrapped with a cipher, and the key that comes out of the
// unwrap is a key pair's half rather than a run of bytes: which import runs is
// decided by the algorithm the call named for it.
const signer = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true,
                                               ["sign", "verify"]);
const signerSpki = await crypto.subtle.exportKey("spki", signer.publicKey);
const wrappedPub = await crypto.subtle.wrapKey("spki", signer.publicKey, gcmKek,
                                               { name: "AES-GCM", iv: wrapIv });
const pubBack = await crypto.subtle.unwrapKey("spki", wrappedPub, gcmKek,
                                              { name: "AES-GCM", iv: wrapIv },
                                              { name: "ECDSA", namedCurve: "P-256" }, true,
                                              ["verify"]);
console.log("spki back:", pubBack.type,
            hex(await crypto.subtle.exportKey("spki", pubBack)) === hex(signerSpki));

// interleaves the two can see.
crypto.subtle.digest("SHA-256", msg).then(() => console.log("digest last"));
queueMicrotask(() => {
  console.log("micro1");
  queueMicrotask(() => console.log("micro2"));
});
