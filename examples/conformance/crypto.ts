// `node:crypto`, the part that is built: one-shot digests, random bytes and a
// constant-time comparison. Everything here has to be byte-identical to node.
import { hash, randomUUID, randomBytes, timingSafeEqual, getRandomValues, createHash, createHmac } from "node:crypto";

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
