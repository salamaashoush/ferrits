// `node:crypto`, the part that is built: one-shot digests, random bytes and a
// constant-time comparison. Everything here has to be byte-identical to node.
import { hash, randomUUID, randomBytes, timingSafeEqual, getRandomValues, createHash, createHmac,
         createCipheriv, createDecipheriv, pbkdf2Sync, randomInt,
         generateKeyPairSync, createSecretKey } from "node:crypto";

const enc = new TextEncoder();

// The empty message, whose digest every implementation is checked against.
console.log(hash("sha256", enc.encode("")));
console.log(hash("sha1", enc.encode("")));
console.log(hash("md5", enc.encode("")));
console.log(hash("sha512", enc.encode("")));

// A short one, and the same message under every name the runtime accepts.
const abc = enc.encode("abc");
console.log(hash("sha256", abc));
console.log(hash("sha-256", abc));
console.log(hash("sha224", abc));
console.log(hash("sha384", abc));
console.log(hash("sha512", abc));

// A message that crosses the block boundary, which is where a padding bug
// shows up and a short one does not: 55, 56 and 64 bytes.
for (const n of [55, 56, 64, 119, 120, 128]) {
  let s = "";
  for (let i = 0; i < n; i++) s += "a";
  console.log(n, hash("sha256", enc.encode(s)));
}

// Random is not comparable, so what is checked is its shape.
const r = randomBytes(32);
console.log("randomBytes:", r.length, r.byteLength);
const r2 = randomBytes(0);
console.log("empty:", r2.length);

const u = randomUUID();
console.log("uuid length:", u.length);
console.log("uuid dashes:", u[8] === "-", u[13] === "-", u[18] === "-", u[23] === "-");
console.log("uuid version:", u[14]);
console.log("uuid variant:", ["8", "9", "a", "b"].includes(u[19]!));
const u2 = randomUUID();
console.log("distinct:", u !== u2);

const filled = new Uint8Array(16);
const back = getRandomValues(filled);
console.log("getRandomValues same array:", back === filled, back.length);

// The comparison, which answers on equal content and throws on a length
// mismatch rather than answering false.
const a = enc.encode("secret-value-here");
const b = enc.encode("secret-value-here");
const c = enc.encode("secret-value-heXe");
console.log("equal:", timingSafeEqual(a, b));
console.log("differ:", timingSafeEqual(a, c));
try {
  timingSafeEqual(a, enc.encode("short"));
  console.log("never reached");
} catch (e) {
  console.log("length mismatch:", e instanceof Error);
}

// A digest neither engine implements is an Error from both. The message is
// each engine's own, so what is compared is that it threw.
try {
  console.log(hash("not-a-digest", abc));
  console.log("never reached");
} catch (e) {
  console.log("refused:", e instanceof Error);
}

// The streaming pair. `createHash(a).update(b).digest()` written as one
// expression is reduced to the one-shot above and never builds an object; the
// answers have to be the same either way, which is what the pairs below check.
console.log(createHash("sha256").update("abc").digest("hex"));
console.log(createHash("sha256").update(abc).digest("hex"));
console.log(createHash("sha512").update("abc").digest("hex"));
console.log(createHash("md5").update("").digest("hex"));

const streamed = createHash("sha256");
streamed.update("a");
streamed.update("b");
streamed.update(enc.encode("c"));
console.log("streamed:", streamed.digest("hex"));

// The three spellings of one digest.
console.log(createHash("sha256").update("abc").digest("base64"));
console.log(createHash("sha256").update("abc").digest("base64url"));
const raw = createHash("sha1").update("abc").digest();
console.log("bytes:", raw.length, raw[0], raw[19]);

// A forked state, which hashes a common prefix once.
const prefix = createHash("sha256");
prefix.update("ab");
const forked = prefix.copy();
prefix.update("c");
forked.update("d");
console.log("copy:", prefix.digest("hex"));
console.log("copy:", forked.digest("hex"));

// RFC 4231's second test case, and the same key given as bytes.
console.log(createHmac("sha256", "Jefe").update("what do ya want for nothing?").digest("hex"));
console.log(createHmac("sha256", enc.encode("Jefe")).update("what do ya want for nothing?").digest("hex"));
console.log(createHmac("sha512", "key").update(abc).digest("base64"));

const keyed = createHmac("sha256", "key");
keyed.update("one");
keyed.update("two");
console.log("hmac streamed:", keyed.digest("hex"));

// Node finalises the object on `digest`, so a second call throws rather than
// answering the same bytes again.
const spent = createHash("sha256");
spent.update("x");
spent.digest("hex");
try {
  spent.digest("hex");
  console.log("never reached");
} catch (e) {
  console.log("digest twice:", e instanceof Error);
}

// A digest name neither engine knows, from the streaming half too.
try {
  createHash("not-a-digest").update("x").digest("hex");
  console.log("never reached");
} catch (e) {
  console.log("refused:", e instanceof Error);
}

// The password stretch, against RFC 6070's vectors and one of node's own.
function hex(b: Uint8Array): string {
  let out = "";
  for (let i = 0; i < b.length; i++) out += b[i]!.toString(16).padStart(2, "0");
  return out;
}
console.log("pbkdf2 sha1:", hex(pbkdf2Sync("password", enc.encode("salt"), 1, 20, "sha1")));
console.log("pbkdf2 sha1:", hex(pbkdf2Sync("password", enc.encode("salt"), 4096, 20, "sha1")));
console.log("pbkdf2 sha256:", hex(pbkdf2Sync("password", enc.encode("salt"), 4096, 32, "sha256")));
console.log("pbkdf2 sha512:", pbkdf2Sync("p", enc.encode("s"), 10, 64, "sha512").length);

// A uniform integer, which is not comparable, so what is checked is its range
// and that every value is an integer.
let lo = 1000;
let hi = -1;
let whole = true;
for (let i = 0; i < 50000; i++) {
  const v = randomInt(3, 9);
  if (v < lo) lo = v;
  if (v > hi) hi = v;
  if (v !== Math.floor(v)) whole = false;
}
console.log("randomInt range:", lo, hi, whole);
let below = 0;
for (let i = 0; i < 50000; i++) if (randomInt(2) === 0) below++;
console.log("randomInt one arg:", below > 22000 && below < 28000);
try {
  randomInt(5, 5);
  console.log("never reached");
} catch (e) {
  console.log("empty range:", e instanceof Error);
}

// The streaming cipher, fed in two pieces so the partial block is exercised.
const ckey = new Uint8Array(32);
for (let i = 0; i < 32; i++) ckey[i] = i;
const nonce = new Uint8Array(12);
for (let i = 0; i < 12; i++) nonce[i] = i + 1;
const block = new Uint8Array(16);
for (let i = 0; i < 16; i++) block[i] = i;
const plain = enc.encode("the quick brown fox jumps over the lazy dog");

function join(parts: Uint8Array[]): Uint8Array {
  let n = 0;
  for (const p of parts) n += p.length;
  const out = new Uint8Array(n);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

const gcm = createCipheriv("aes-256-gcm", ckey, nonce);
const sealed = join([gcm.update(plain.subarray(0, 10)), gcm.update(plain.subarray(10)), gcm.final()]);
const gtag = gcm.getAuthTag();
console.log("gcm:", hex(sealed));
console.log("gcm tag:", hex(gtag));
const ungcm = createDecipheriv("aes-256-gcm", ckey, nonce);
ungcm.setAuthTag(gtag);
console.log("gcm back:", new TextDecoder().decode(join([ungcm.update(sealed), ungcm.final()])));

// The additional data authenticates without encrypting, so the body is the
// same and the tag is not.
const withAad = createCipheriv("aes-256-gcm", ckey, nonce);
withAad.setAAD(enc.encode("header"));
const aadBody = join([withAad.update(plain), withAad.final()]);
console.log("aad:", hex(aadBody) === hex(sealed), hex(withAad.getAuthTag()) !== hex(gtag));

// A tag that does not check out must not decrypt.
const wrong = gtag.slice();
wrong[0] = wrong[0]! ^ 1;
const bad = createDecipheriv("aes-256-gcm", ckey, nonce);
bad.setAuthTag(wrong);
try {
  bad.update(sealed);
  bad.final();
  console.log("never reached");
} catch (e) {
  console.log("tampered:", e instanceof Error);
}

// CBC pads to the block and CTR does not.
const cbc = createCipheriv("aes-256-cbc", ckey, block);
const padded = join([cbc.update(plain), cbc.final()]);
console.log("cbc:", hex(padded), padded.length % 16 === 0);
const uncbc = createDecipheriv("aes-256-cbc", ckey, block);
console.log("cbc back:", new TextDecoder().decode(join([uncbc.update(padded), uncbc.final()])));
const ctr = createCipheriv("aes-256-ctr", ckey, block);
const counted = join([ctr.update(plain), ctr.final()]);
console.log("ctr:", hex(counted), counted.length === plain.length);

// A name and a key length neither engine takes.
try {
  createCipheriv("not-a-cipher", ckey, block);
  console.log("never reached");
} catch (e) {
  console.log("unknown cipher:", e instanceof Error);
}
try {
  createCipheriv("aes-256-cbc", new Uint8Array(16), block);
  console.log("never reached");
} catch (e) {
  console.log("wrong key length:", e instanceof Error);
}

// node's own key type, which `crypto.subtle` calls a `CryptoKey` and this API
// calls a `KeyObject`. The same key underneath; what differs is the surface
// and the name each API gives an algorithm, `ed25519` here against the
// `Ed25519` the other one answers.
const ed = generateKeyPairSync("ed25519");
console.log("kinds:", ed.publicKey.type, ed.privateKey.type);
console.log("family:", ed.publicKey.asymmetricKeyType, ed.privateKey.asymmetricKeyType);
console.log("same:", ed.publicKey.equals(ed.publicKey), ed.publicKey.equals(ed.privateKey));

// A public key is SPKI and a private one PKCS#8, which is what each half of
// the pair implies. PEM is that DER in base64 between the two labels; the
// bytes are the same either way, so the two encodings agree by construction.
const pem = ed.publicKey.export({ format: "pem", type: "spki" });
const der = ed.publicKey.export({ format: "der", type: "spki" });
console.log("pem:", pem.startsWith("-----BEGIN PUBLIC KEY-----"),
            pem.trimEnd().endsWith("-----END PUBLIC KEY-----"));
console.log("der:", der.length, der[0]);
console.log("private pem:", ed.privateKey.export({ format: "pem", type: "pkcs8" })
                              .startsWith("-----BEGIN PRIVATE KEY-----"));

// The other three families BoringSSL has. A key type it lacks is refused by
// name rather than approximated, which is why `dsa` and `ed448` are not here.
const ec = generateKeyPairSync("ec", { namedCurve: "P-256" });
const rsa = generateKeyPairSync("rsa", { modulusLength: 2048 });
const x = generateKeyPairSync("x25519");
console.log("families:", ec.publicKey.asymmetricKeyType, rsa.publicKey.asymmetricKeyType,
            x.publicKey.asymmetricKeyType);
console.log("rsa spki:", rsa.publicKey.export({ format: "der", type: "spki" }).length);

// A secret key is its bytes and names no algorithm: what it is for is decided
// where it is used rather than where it is made.
const secret = createSecretKey(new Uint8Array(32));
console.log("secret:", secret.type, secret.symmetricKeySize);
